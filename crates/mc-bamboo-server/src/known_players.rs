//! 来过的人：最后一次什么时候来、玩了多久、下线时在哪，从存档、统计和大事记里读。
//!
//! 只读，什么都不写。登录时读存档的那条路会把坏文件另存一份，这里不能用它：读不出来的一项就空着。
//!
//! Everyone who has been here: when they last came, how long they played and where they left, from
//! the saves, the statistics and the timeline.
//!
//! Read only. The path that reads a save at login keeps a copy of a damaged file, so it must not be
//! used here: whatever cannot be read stays empty.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs, io,
    ops::ControlFlow,
    path::Path,
    time::UNIX_EPOCH,
};

use mc_bamboo_advancements::AdvancementTree;
use mc_bamboo_data::world_data::{self, WorldData};
use mc_bamboo_game::management::{
    carried::{Belongings, Carried},
    roster::{Ban, Rosters},
};
use mc_bamboo_storage::{player_data::PlayerData, world_dir::WorldDir};
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::{lists::USER_CACHE_FILE, timeline::Timeline};

/// 一页最多这么多人。 / The most players in one page.
const MAX_PAGE: usize = 200;
/// 详情里最近的几件事。 / How many recent events the detail shows.
const RECENT: usize = 10;
/// 玩家的文件不会有这么大，再大的不读。 / No player file is this large; larger ones are not read.
const MAX_FILE: u64 = 64 << 20;
const MILLIS_PER_TICK: i64 = 50;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownPlayer {
    #[serde(serialize_with = "written")]
    pub uuid: Uuid,
    pub name: String,
    pub online: bool,
    pub last_seen_ms: Option<i64>,
    /// 大事记里第一次来的时刻；那之前就来过的是空的。
    /// Their first visit by the timeline; empty when they had come before it began.
    pub first_seen_ms: Option<i64>,
    pub op_level: u8,
    pub whitelisted: bool,
    pub banned: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct KnownPage {
    pub players: Vec<KnownPlayer>,
    /// 从哪接着翻；没有了是空的。 / Where the next page starts, empty at the end.
    pub next: Option<String>,
    /// 符合的一共几个人。 / How many match altogether.
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Place {
    pub dim: String,
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Advancements {
    pub done: usize,
    pub total: usize,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerDetail {
    #[serde(flatten)]
    pub player: KnownPlayer,
    pub played_ms: i64,
    pub deaths: i64,
    pub mob_kills: i64,
    pub player_kills: i64,
    pub advancements: Option<Advancements>,
    pub last_place: Option<Place>,
    pub respawn: Option<Place>,
    pub ban: Option<Ban>,
    pub recent: Vec<Value>,
}

/// 一个人身上和末影箱里有什么。 / What a player carries and keeps in the ender chest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerInventory {
    #[serde(serialize_with = "written")]
    pub uuid: Uuid,
    pub source: Source,
    /// 是什么时刻的样子；存档读不出来时是空的。 / When it was so; `None` if the save is unreadable.
    pub at_ms: Option<i64>,
    #[serde(flatten)]
    pub belongings: Belongings,
    /// 存档坏了，这是再前一份的，或者什么都没有。
    /// The save is damaged and this is the one before it, or nothing.
    pub damaged: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Live,
    Save,
}

impl PlayerInventory {
    /// 在线的人现在的样子；不在线时是空的。
    /// How it is right now for someone online, `None` for anyone else.
    pub fn live(uuid: Uuid, carried: &Carried) -> Option<Self> {
        let player = carried.player.as_deref()?;
        let _bound = carried.world.bind();
        Some(Self {
            uuid,
            source: Source::Live,
            at_ms: Some(crate::timeline::now_ms() as i64),
            belongings: Belongings::of(player),
            damaged: false,
        })
    }

    /// 最后一次存盘的样子，只读；从来没存过的返回 `None`。`world` 是正在跑的世界的编号表：数据包加的
    /// 附魔只有它认得，没给就当没有数据包，认不出的那几件算进读不出来的。
    ///
    /// As last saved, read only, or `None` when there is no save. `world` holds the tables of the
    /// running world, which alone know enchantments from data packs. Without it there are none, and
    /// items that need them count as unreadable.
    pub fn saved(world_dir: &Path, uuid: Uuid, world: Option<&WorldData>) -> Option<Self> {
        let _bound = world.map_or_else(world_data::bind_built_in, WorldData::bind);
        let dir = WorldDir::new(world_dir);
        let id = uuid.to_string();
        let mut there = false;
        let mut damaged = false;
        for path in [dir.player_dat(&id), dir.player_dat_old(&id)] {
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            there = true;
            let Some(player) = contents(&path).and_then(|bytes| PlayerData::from_gzip(&bytes).ok())
            else {
                damaged = true;
                continue;
            };
            return Some(Self {
                uuid,
                source: Source::Save,
                at_ms: written_at(&meta),
                belongings: Belongings::of(&player),
                damaged,
            });
        }
        there.then(|| Self {
            uuid,
            source: Source::Save,
            at_ms: None,
            belongings: Belongings::default(),
            damaged,
        })
    }
}

/// 从哪里看。 / Where to look.
pub struct Sources<'a> {
    pub server_dir: &'a Path,
    pub world_dir: &'a Path,
    /// 四份管理名单，[`crate::ServerHandle::rosters`] 的样子。 / The admin lists in that shape.
    pub rosters: &'a Rosters,
    pub online: &'a [(Uuid, String)],
    pub timeline: Option<&'a Timeline>,
}

/// 大事记里关于一个人的。 / What the timeline knows about a player.
#[derive(Default)]
struct Past {
    name: String,
    first: Option<i64>,
    /// 最近一件是离开时，离开的时刻。 / When they left, if that was the last thing they did.
    left: Option<i64>,
}

impl Sources<'_> {
    /// 按最后一次来排，在线的在最前面。`query` 是名字的一部分，也认整个 UUID。
    /// Latest first, with players online before everyone else. `query` is part of a name, or a
    /// whole UUID.
    pub fn page(&self, query: &str, cursor: Option<&str>, limit: usize) -> io::Result<KnownPage> {
        let query = query.trim().to_lowercase();
        let mut players = self.everyone()?;
        if !query.is_empty() {
            players.retain(|player| {
                player.name.to_lowercase().contains(&query) || player.uuid.to_string() == query
            });
        }
        let total = players.len();
        players.sort_unstable_by_key(order);
        if let Some(after) = cursor.and_then(parse_cursor) {
            players.retain(|player| order(player) > after);
        }
        let limit = limit.clamp(1, MAX_PAGE);
        let more = players.len() > limit;
        players.truncate(limit);
        let next = players.last().filter(|_| more).map(|player| {
            let (seen, uuid) = order(player);
            format!("{}_{uuid}", seen.0)
        });
        Ok(KnownPage {
            players,
            next,
            total,
        })
    }

    /// 一个人的详情；没来过的返回 `None`。 / One player, or `None` for someone never seen.
    pub fn detail(&self, uuid: Uuid) -> io::Result<Option<PlayerDetail>> {
        let Some(player) = self.everyone()?.into_iter().find(|p| p.uuid == uuid) else {
            return Ok(None);
        };
        let world = WorldDir::new(self.world_dir);
        let id = uuid.to_string();
        // 物品要按编号表读，这条线程不属于哪个世界。
        // Items are read by tables, and this thread belongs to no world.
        let _bound = world_data::bind_built_in();
        let save = [world.player_dat(&id), world.player_dat_old(&id)]
            .iter()
            .find_map(|path| PlayerData::from_gzip(&contents(path)?).ok());
        let stats = contents(&world.player_stats(&id))
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .unwrap_or_default();
        let custom = &stats["stats"]["minecraft:custom"];
        let stat = |name: &str| custom[name].as_i64().unwrap_or(0).max(0);
        let place = |dim: &str, [x, y, z]: [f64; 3]| Place {
            dim: dim.to_owned(),
            x,
            y,
            z,
        };
        let ban = self.rosters.bans.iter().find(|ban| ban.id == uuid);
        Ok(Some(PlayerDetail {
            played_ms: stat("minecraft:play_time").saturating_mul(MILLIS_PER_TICK),
            deaths: stat("minecraft:deaths"),
            mob_kills: stat("minecraft:mob_kills"),
            player_kills: stat("minecraft:player_kills"),
            advancements: advancements(&world, &id),
            last_place: save
                .as_ref()
                .filter(|save| save.position.iter().all(|at| at.is_finite()))
                .map(|save| place(&save.dimension, save.position)),
            respawn: save
                .as_ref()
                .and_then(|save| save.respawn.as_ref())
                .map(|respawn| place(&respawn.dimension, respawn.pos.map(f64::from))),
            ban: ban.map(|entry| entry.ban.clone()),
            recent: self.recent(uuid, &player.name),
            player,
        }))
    }

    fn everyone(&self) -> io::Result<Vec<KnownPlayer>> {
        let mut seen = saves(&WorldDir::new(self.world_dir).players_data_dir())?;
        for (uuid, _) in self.online {
            seen.entry(*uuid).or_default();
        }
        let past = self.past();
        let cached = cached_names(&self.server_dir.join(USER_CACHE_FILE));
        let online: HashMap<_, _> = self.online.iter().map(|(id, name)| (*id, name)).collect();
        let Rosters {
            operators,
            whitelist,
            bans,
            ..
        } = self.rosters;
        let operator_names = operators.iter().map(|entry| (entry.id, &*entry.name));
        let listed_names = whitelist.iter().map(|entry| (entry.id, &*entry.name));
        let banned_names = bans.iter().map(|entry| (entry.id, &*entry.name));
        let named: HashMap<_, _> = operator_names
            .chain(listed_names)
            .chain(banned_names)
            .collect();
        let operators: HashMap<_, _> = operators.iter().map(|op| (op.id, op.level)).collect();
        let whitelist: HashSet<_> = whitelist.iter().map(|entry| entry.id).collect();
        let bans: HashSet<_> = bans.iter().map(|entry| entry.id).collect();
        let now = crate::timeline::now_ms() as i64;
        let players = seen.into_iter().map(|(uuid, saved)| {
            let past = past.get(&uuid);
            let is_online = online.contains_key(&uuid);
            let name = online
                .get(&uuid)
                .map(|name| name.as_str())
                .or_else(|| cached.get(&uuid).map(String::as_str))
                .or_else(|| past.map(|past| &*past.name).filter(|name| !name.is_empty()))
                .or_else(|| named.get(&uuid).copied());
            KnownPlayer {
                name: name.map_or_else(|| uuid.to_string(), str::to_owned),
                online: is_online,
                // 恢复过备份以后文件的时间全是恢复那一刻，大事记里有的更准。
                // After a restore every file carries the time of the restore; the timeline is
                // right where it knows.
                last_seen_ms: if is_online {
                    Some(now)
                } else {
                    past.and_then(|past| past.left).or(saved)
                },
                first_seen_ms: past.and_then(|past| past.first),
                op_level: operators.get(&uuid).copied().unwrap_or(0),
                whitelisted: whitelist.contains(&uuid),
                banned: bans.contains(&uuid),
                uuid,
            }
        });
        Ok(players.collect())
    }

    fn past(&self) -> HashMap<Uuid, Past> {
        let mut players = HashMap::<Uuid, Past>::new();
        let Some(timeline) = self.timeline else {
            return players;
        };
        timeline.walk(|event| {
            let kind = event["kind"].as_str().unwrap_or_default();
            if matches!(kind, "joined" | "left")
                && let Some(uuid) = event["uuid"].as_str().and_then(|id| id.parse().ok())
            {
                let at = event["atMs"].as_i64();
                // 从新往旧看，先碰到的是最近的。 / Newest first, so the first one met is the latest.
                let past = players.entry(uuid).or_insert_with(|| Past {
                    name: event["name"].as_str().unwrap_or_default().to_owned(),
                    first: None,
                    left: at.filter(|_| kind == "left"),
                });
                if event["first"] == true {
                    past.first = at;
                }
            }
            ControlFlow::Continue(())
        });
        players
    }

    /// 和这个人有关的最近几件事，不管是他做的还是对他做的。
    /// The latest events about this player, whether they did it or it was done to them.
    fn recent(&self, uuid: Uuid, name: &str) -> Vec<Value> {
        let mut events = VecDeque::new();
        let Some(timeline) = self.timeline else {
            return Vec::new();
        };
        let id = uuid.to_string();
        timeline.walk(|event| {
            let names = |key: &str| {
                let list = event[key].as_array();
                list.is_some_and(|list| list.iter().any(|one| one == name))
            };
            let about = event["uuid"] == *id
                || event["by"]["uuid"] == *id
                || (event["kind"] == "roster" && event["name"] == name)
                || names("players")
                || names("online");
            if about {
                events.push_back(event.clone());
            }
            if events.len() == RECENT {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        });
        events.into()
    }
}

fn written<S: serde::Serializer>(uuid: &Uuid, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_str(uuid)
}

/// 排在前面的更小：在线的、最近来的。 / Smaller comes first: online, then most recent.
fn order(player: &KnownPlayer) -> (std::cmp::Reverse<i64>, Uuid) {
    let seen = if player.online {
        i64::MAX
    } else {
        player.last_seen_ms.unwrap_or(i64::MIN)
    };
    (std::cmp::Reverse(seen), player.uuid)
}

fn parse_cursor(cursor: &str) -> Option<(std::cmp::Reverse<i64>, Uuid)> {
    let (seen, uuid) = cursor.split_once('_')?;
    Some((std::cmp::Reverse(seen.parse().ok()?), uuid.parse().ok()?))
}

/// 有存档的人和存档最后写的时刻。只剩 `.dat_old` 的也算。
/// Whoever has a save and when it was last written. A lone `.dat_old` counts too.
fn saves(directory: &Path) -> io::Result<HashMap<Uuid, Option<i64>>> {
    let mut players = HashMap::new();
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(players),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some((id, "dat" | "dat_old")) = name.to_str().and_then(|name| name.split_once('.'))
        else {
            continue;
        };
        // 只认标准写法：`<uuid>_corrupted_….dat` 这些不算人。
        // Only the plain form counts; `<uuid>_corrupted_….dat` is nobody.
        let Some(uuid) = id
            .parse::<Uuid>()
            .ok()
            .filter(|uuid| uuid.to_string() == id)
        else {
            continue;
        };
        let written = entry.metadata().ok().and_then(|meta| written_at(&meta));
        let seen = players.entry(uuid).or_default();
        *seen = written.max(*seen);
    }
    Ok(players)
}

fn written_at(meta: &fs::Metadata) -> Option<i64> {
    let passed = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(passed.as_millis() as i64)
}

fn cached_names(path: &Path) -> HashMap<Uuid, String> {
    let entries = contents(path)
        .and_then(|bytes| serde_json::from_slice::<Vec<Value>>(&bytes).ok())
        .unwrap_or_default();
    entries
        .iter()
        .filter_map(|entry| {
            let uuid = entry["uuid"].as_str()?.parse().ok()?;
            Some((uuid, entry["name"].as_str()?.to_owned()))
        })
        .collect()
}

/// 整个文件；没有、不是普通文件、大得不像话时是空的。
/// The whole file, or nothing when it is missing, not a regular file or absurdly large.
fn contents(path: &Path) -> Option<Vec<u8>> {
    let meta = fs::metadata(path).ok()?;
    (meta.is_file() && meta.len() <= MAX_FILE).then_some(())?;
    fs::read(path).ok()
}

/// 做到了几个看得见的进度（配方解锁不算）。数据包另加的不在里面。
/// How many of the visible advancements are done, recipe unlocks aside. Those added by data packs
/// are not counted.
fn advancements(world: &WorldDir, id: &str) -> Option<Advancements> {
    let file = contents(&world.player_advancements(id))?;
    let file: Value = serde_json::from_slice(&file).ok()?;
    let tree = AdvancementTree::global();
    let shown = |id: &str| {
        let node = tree.node(id);
        node.is_some_and(|node| node.advancement.display.is_some())
    };
    let done = file.as_object()?.iter();
    Some(Advancements {
        done: done
            .filter(|(id, progress)| progress["done"] == true && shown(id))
            .count(),
        total: tree.displayed.len(),
    })
}

#[cfg(test)]
mod tests;
