//! 任何线程都能读的名单：主控在进出服和改语言时发布一份不可变快照。
//! The roster readable on any thread: an immutable snapshot the master publishes when someone
//! joins, leaves or changes language.
use super::super::handle;
use crate::{admin::UserCacheEntry, inbound::PlayerId};
use mc_bamboo_plugin::{
    PlayersAnywhere,
    abi::{self, Handle, PlayerRef, Status},
};
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::{
        Arc, RwLock,
        atomic::{AtomicI32, AtomicU64, Ordering},
    },
};
use uuid::Uuid;

/// 不常变的文字，几份快照共用一份。 / Text that rarely changes, shared between snapshots.
#[derive(Clone, Default)]
pub(crate) struct Profile {
    pub name: String,
    pub language: String,
    pub address: String,
    pub host: String,
    pub brand: String,
    /// 小写的名字，查找用。 / Lowercase name for lookups.
    folded: String,
    /// 直接改数，不为它换快照。 / Updated in place; it never costs a new snapshot.
    latency: Arc<AtomicI32>,
}

struct Seat {
    id: PlayerId,
    uuid: Uuid,
    /// 插件隐掉的那几位，`HIDE_*`。 / The `HIDE_*` bits plugins hide.
    hidden: u32,
    profile: Arc<Profile>,
}

/// 一份快照，按 [`PlayerId`] 排，也就是进服先后。
/// One snapshot, ordered by [`PlayerId`], which is join order.
#[derive(Default)]
pub(crate) struct Online {
    version: u64,
    seats: Vec<Seat>,
}

impl Online {
    fn seat(&self, id: PlayerId) -> Option<&Seat> {
        let index = self.seats.binary_search_by_key(&id, |seat| seat.id).ok()?;
        self.seats.get(index)
    }
    pub(crate) fn name(&self, id: PlayerId) -> Option<&str> {
        Some(&self.seat(id)?.profile.name)
    }
}

#[derive(Default)]
struct Known {
    names: HashMap<Uuid, String>,
    uuids: HashMap<String, Uuid>,
}

impl Known {
    fn learn(&mut self, uuid: Uuid, name: &str) {
        let folded = name.to_lowercase();
        if let Some(old) = self.names.insert(uuid, name.to_owned()) {
            let old = old.to_lowercase();
            if old != folded && self.uuids.get(&old) == Some(&uuid) {
                self.uuids.remove(&old);
            }
        }
        self.uuids.insert(folded, uuid);
    }
}

pub(crate) struct Roster {
    /// 区分同一条线程上先后读到的几个服务器，测试里会有。
    /// Tells apart several servers read on one thread, as tests do.
    serial: u64,
    version: AtomicU64,
    online: RwLock<Arc<Online>>,
    known: RwLock<Known>,
}

thread_local! {
    /// 这条线程上次读到的快照。版本没变就不碰锁。
    /// The snapshot this thread read last; the lock is skipped while the version is unchanged.
    static SEEN: RefCell<Option<(u64, Arc<Online>)>> = const { RefCell::new(None) };
}

impl Profile {
    /// 只有名字的一份，别的没报。 / A profile with only a name; nothing else was reported.
    pub(crate) fn named(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            folded: name.to_lowercase(),
            ..Self::default()
        }
    }
}

impl Roster {
    pub(crate) fn new() -> Arc<Self> {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        Arc::new(Self {
            serial: SERIAL.fetch_add(1, Ordering::Relaxed),
            version: AtomicU64::new(0),
            online: RwLock::default(),
            known: RwLock::default(),
        })
    }

    fn read<T>(&self, work: impl FnOnce(&Online) -> T) -> T {
        SEEN.with_borrow_mut(|seen| {
            let version = self.version.load(Ordering::Acquire);
            let fresh = seen.as_ref().is_some_and(|(serial, online)| {
                *serial == self.serial && online.version == version
            });
            if !fresh {
                *seen = Some((self.serial, self.online.read().unwrap().clone()));
            }
            work(&seen.as_ref().expect("刚放进去").1)
        })
    }

    /// 此刻的一份，回调里要借着名字用时拿它。 / The current snapshot, for borrowing names from.
    pub(crate) fn snapshot(&self) -> Arc<Online> {
        self.online.read().unwrap().clone()
    }

    pub(crate) fn uuid(&self, id: PlayerId) -> Option<Uuid> {
        self.read(|online| online.seat(id).map(|seat| seat.uuid))
    }

    /// 在线的这个人。 / This person, when online.
    pub(crate) fn id_of(&self, uuid: Uuid) -> Option<PlayerId> {
        self.read(|online| {
            let mut seats = online.seats.iter();
            Some(seats.find(|seat| seat.uuid == uuid)?.id)
        })
    }

    fn publish(&self, edit: impl FnOnce(&mut Vec<Seat>)) {
        let mut online = self.online.write().unwrap();
        let mut seats: Vec<Seat> = online
            .seats
            .iter()
            .map(|seat| Seat {
                profile: seat.profile.clone(),
                ..*seat
            })
            .collect();
        edit(&mut seats);
        let version = online.version + 1;
        *online = Arc::new(Online { version, seats });
        self.version.store(version, Ordering::Release);
    }

    /// 进服。同一个 UUID 只留最新的连接。`hidden` 是上次在线时留下的隐身。
    /// A join; only the newest connection of a UUID stays. `hidden` is what was still hidden from
    /// an earlier visit.
    pub(crate) fn join(&self, id: PlayerId, uuid: Uuid, profile: Profile, hidden: u32) {
        self.known.write().unwrap().learn(uuid, &profile.name);
        self.publish(|seats| {
            seats.retain(|seat| seat.uuid != uuid && seat.id != id);
            let at = seats.partition_point(|seat| seat.id < id);
            let seat = Seat {
                id,
                uuid,
                hidden,
                profile: Arc::new(profile),
            };
            seats.insert(at, seat);
        });
    }

    pub(crate) fn leave(&self, id: PlayerId) {
        if self.is_online(id) {
            self.publish(|seats| seats.retain(|seat| seat.id != id));
        }
    }

    /// 隐身变了，照 `what` 重写每个人的那几位。
    /// Hiding changed: rewrite everyone's bits from `what`.
    pub(crate) fn set_hidden(&self, what: impl Fn(&Uuid) -> u32) {
        let stale = |seat: &Seat| seat.hidden != what(&seat.uuid);
        if self.read(|online| online.seats.iter().any(stale)) {
            self.publish(|seats| {
                for seat in seats {
                    seat.hidden = what(&seat.uuid);
                }
            });
        }
    }

    pub(crate) fn set_language(&self, id: PlayerId, language: &str) {
        let changed = self.read(|online| {
            online
                .seat(id)
                .is_some_and(|seat| seat.profile.language != language)
        });
        if changed {
            self.publish(|seats| {
                if let Some(seat) = seats.iter_mut().find(|seat| seat.id == id) {
                    let mut profile = Profile::clone(&seat.profile);
                    language.clone_into(&mut profile.language);
                    seat.profile = Arc::new(profile);
                }
            });
        }
    }

    pub(crate) fn set_latency(&self, id: PlayerId, millis: i32) {
        self.read(|online| {
            if let Some(seat) = online.seat(id) {
                seat.profile.latency.store(millis, Ordering::Relaxed);
            }
        });
    }

    pub(crate) fn latency(&self, id: PlayerId) -> i32 {
        self.read(|online| {
            online
                .seat(id)
                .map_or(0, |seat| seat.profile.latency.load(Ordering::Relaxed))
        })
    }

    pub(crate) fn is_online(&self, id: PlayerId) -> bool {
        self.read(|online| online.seat(id).is_some())
    }

    /// 记下 `usercache` 里的人，最近用过的在前，和存盘的次序一样。
    /// Remember people from the `usercache`, most recent first as it is saved.
    pub(crate) fn learn(&self, entries: &[UserCacheEntry]) {
        let news: Vec<_> = {
            let known = self.known.read().unwrap();
            entries
                .iter()
                .map(|entry| &entry.player)
                .filter(|player| known.names.get(&player.uuid) != Some(&player.name))
                .collect()
        };
        if !news.is_empty() {
            let mut known = self.known.write().unwrap();
            for player in news.into_iter().rev() {
                known.learn(player.uuid, &player.name);
            }
        }
    }

    fn known<T>(&self, read: impl FnOnce(&Known) -> Option<T>) -> Result<T, Status> {
        read(&self.known.read().unwrap()).ok_or(Status::NOT_FOUND)
    }
}

fn reference(seat: &Seat) -> PlayerRef {
    PlayerRef {
        player: handle(seat.id),
        hidden: seat.hidden,
        ..offline(seat.uuid)
    }
}
fn offline(uuid: Uuid) -> PlayerRef {
    let (high, low) = uuid.as_u64_pair();
    PlayerRef {
        uuid: abi::Uuid { high, low },
        ..Default::default()
    }
}

impl PlayersAnywhere for Roster {
    fn player_text(&self, player: Handle, what: u8) -> Result<String, Status> {
        let id = super::super::player_id(player).ok_or(Status::NOT_FOUND)?;
        self.read(|online| {
            let profile = &online.seat(id).ok_or(Status::NOT_FOUND)?.profile;
            Ok(match what {
                abi::PLAYER_TEXT_LANGUAGE => &profile.language,
                abi::PLAYER_TEXT_ADDRESS => &profile.address,
                abi::PLAYER_TEXT_HOST => &profile.host,
                abi::PLAYER_TEXT_BRAND => &profile.brand,
                _ => return Err(Status::INVALID),
            }
            .clone())
        })
    }
    fn online_players(&self) -> Result<Vec<PlayerRef>, Status> {
        Ok(self.read(|online| online.seats.iter().map(reference).collect()))
    }
    fn find_player(&self, name: &str) -> Result<PlayerRef, Status> {
        let folded = name.to_lowercase();
        let here = self.read(|online| {
            let mut seats = online.seats.iter();
            seats
                .find(|seat| seat.profile.folded == folded)
                .map(reference)
        });
        match here {
            Some(found) => Ok(found),
            // 名字可能已经换了人用，按 UUID 再看他在不在线。
            // The name may have changed hands, so ask again by UUID whether they are online.
            None => {
                let uuid = self.known(|known| known.uuids.get(&folded).copied())?;
                Ok(self.by_uuid(uuid).unwrap_or(offline(uuid)))
            }
        }
    }
    fn player_by_uuid(&self, uuid: abi::Uuid) -> Result<PlayerRef, Status> {
        let uuid = Uuid::from_u64_pair(uuid.high, uuid.low);
        match self.by_uuid(uuid) {
            Some(found) => Ok(found),
            None => self.known(|known| known.names.contains_key(&uuid).then(|| offline(uuid))),
        }
    }
    fn known_name(&self, uuid: abi::Uuid) -> Result<String, Status> {
        let uuid = Uuid::from_u64_pair(uuid.high, uuid.low);
        self.known(|known| known.names.get(&uuid).cloned())
    }
}

impl Roster {
    fn by_uuid(&self, uuid: Uuid) -> Option<PlayerRef> {
        self.read(|online| {
            let mut seats = online.seats.iter();
            seats.find(|seat| seat.uuid == uuid).map(reference)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(name: &str) -> Profile {
        Profile {
            language: "zh_cn".into(),
            host: "play.example.com".into(),
            ..Profile::named(name)
        }
    }
    fn refs(roster: &Roster) -> Vec<Handle> {
        let online = roster.online_players().unwrap();
        online.iter().map(|seat| seat.player).collect()
    }

    #[test]
    fn everyone_is_listed_once_in_join_order() {
        let roster = Roster::new();
        let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
        roster.join(PlayerId(7), a, profile("Alex"), 0);
        roster.join(PlayerId(3), b, profile("Steve"), 0);
        assert_eq!(refs(&roster), [4, 8]);
        // 同一个人顶号：旧连接的离开来得更晚也不会把新的带走。
        // Taking over a session: the old connection leaving later does not remove the new one.
        roster.join(PlayerId(9), a, profile("Alex"), 0);
        assert_eq!(refs(&roster), [4, 10]);
        roster.leave(PlayerId(7));
        assert_eq!(refs(&roster), [4, 10]);
        roster.leave(PlayerId(9));
        assert_eq!(refs(&roster), [4]);
        let gone = roster.find_player("aLEX").unwrap();
        assert_eq!((gone.player, gone.uuid.low), (0, 1));
        assert_eq!(roster.known_name(gone.uuid).as_deref(), Ok("Alex"));
        assert_eq!(roster.find_player("nobody"), Err(Status::NOT_FOUND));
        assert_eq!(
            roster.player_text(8, abi::PLAYER_TEXT_HOST),
            Err(Status::NOT_FOUND)
        );
    }

    #[test]
    fn a_renamed_player_answers_to_the_new_name_only() {
        let roster = Roster::new();
        let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
        roster.join(PlayerId(1), a, profile("Old"), 0);
        roster.leave(PlayerId(1));
        roster.join(PlayerId(2), a, profile("New"), 0);
        assert_eq!(roster.find_player("old"), Err(Status::NOT_FOUND));
        // 腾出来的名字被别人用了。 / Someone else takes the freed name.
        roster.join(PlayerId(3), b, profile("Old"), 0);
        assert_eq!(roster.find_player("OLD").unwrap().player, 4);
        let entry = |uuid, name: &str| UserCacheEntry {
            player: crate::admin::NameAndId {
                uuid,
                name: name.into(),
            },
            expires: 0,
        };
        let seen = Uuid::from_u128(5);
        roster.learn(&[entry(seen, "Third"), entry(Uuid::from_u128(4), "third")]);
        assert_eq!(roster.find_player("Third").unwrap().uuid.low, 5);
        roster.set_language(PlayerId(3), "en_us");
        roster.set_latency(PlayerId(3), 40);
        assert_eq!(
            roster.player_text(4, abi::PLAYER_TEXT_LANGUAGE).unwrap(),
            "en_us"
        );
        assert_eq!(roster.latency(PlayerId(3)), 40);
    }

    #[test]
    fn readers_never_see_a_half_published_list() {
        let roster = Roster::new();
        // 一直是成对进出；读的人只能看到偶数个，而且版本不倒退。
        // People come and go in pairs: readers only ever see even counts.
        let stop = &std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            let readers: Vec<_> = (0..4)
                .map(|_| {
                    let roster = &roster;
                    scope.spawn(move || {
                        let mut last = 0;
                        while !stop.load(Ordering::Relaxed) {
                            let (version, count) =
                                roster.read(|online| (online.version, online.seats.len()));
                            assert!(version >= last && count.is_multiple_of(2));
                            last = version;
                        }
                    })
                })
                .collect();
            for round in 0..2_000 {
                roster.publish(|seats| {
                    if round % 2 == 0 {
                        seats.extend((0..2).map(|id| Seat {
                            id: PlayerId(id),
                            uuid: Uuid::from_u128(id as u128),
                            hidden: 0,
                            profile: Default::default(),
                        }));
                    } else {
                        seats.clear();
                    }
                });
            }
            stop.store(true, Ordering::Relaxed);
            for reader in readers {
                reader.join().unwrap();
            }
        });
    }
}
