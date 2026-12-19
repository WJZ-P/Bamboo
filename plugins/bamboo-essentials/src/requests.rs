//! Pending visits are per connection. Keep a local copy of the player's
//! saved preference so a request never reads data from a different island.
use super::{Api, DataTarget, Essentials, Handle, PersistentKey, Place, Status, abi};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

pub const ASK: u64 = 6;
pub const ACCEPT: u64 = 7;
pub const DENY: u64 = 8;
pub const CANCEL: u64 = 9;
pub const TOGGLE: u64 = 10;
const RECEIVING: PersistentKey<i8> = PersistentKey::new("tpa_receiving");
pub const INVALID_PREFERENCE: &str = "传送接收设置读取异常，已暂停接收，原数据未修改。请联系服主。";
const TIMEOUT: Duration = Duration::from_secs(30);
const COOLDOWN: Duration = Duration::from_secs(5);
const EXPIRED: &str = "没有匹配的传送申请，可能已过期或取消。";
const UNAVAILABLE: &str = "玩家不在线、已死亡或正在旁观。";
const NAME: &str = "请填写一位在线玩家的完整名字，不支持选择器。";

pub fn receiving(api: Api, who: Handle) -> Result<bool, Status> {
    match RECEIVING.get(api, DataTarget::player(who))? {
        None | Some(1) => Ok(true),
        Some(0) => Ok(false),
        Some(_) => Err(Status::INVALID),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Peer {
    pub handle: Handle,
    uuid: [u64; 2],
    generation: u64,
}

impl Peer {
    pub fn uuid(self) -> abi::Uuid {
        abi::Uuid {
            high: self.uuid[0],
            low: self.uuid[1],
        }
    }

    fn matches(self, info: abi::PlayerInfo) -> bool {
        self.uuid == [info.uuid.high, info.uuid.low] && info.game_mode != 3
    }
}

struct Session {
    peer: Peer,
    name: String,
    dead: bool,
    spectator: bool,
    receiving: bool,
    last_request: Option<Instant>,
    last_prompt: Option<Instant>,
}

#[derive(Clone, Copy)]
pub struct Visit {
    pub guest: Peer,
    pub host: Peer,
    created: Instant,
}

impl Visit {
    pub fn involves(self, player: Handle) -> bool {
        self.guest.handle == player || self.host.handle == player
    }
}

#[derive(Default)]
pub struct Requests {
    online: HashMap<Handle, Session>,
    waiting: Vec<Visit>,
    generation: u64,
}

impl Requests {
    pub fn join(&mut self, handle: Handle, name: String, info: abi::PlayerInfo, receiving: bool) {
        self.leave(handle);
        self.generation += 1;
        self.online.insert(
            handle,
            Session {
                name,
                peer: Peer {
                    handle,
                    uuid: [info.uuid.high, info.uuid.low],
                    generation: self.generation,
                },
                dead: false,
                spectator: info.game_mode == 3,
                receiving,
                last_request: None,
                last_prompt: None,
            },
        );
    }

    pub fn leave(&mut self, who: Handle) {
        self.online.remove(&who);
        self.waiting.retain(|r| !r.involves(who));
    }

    fn set_receiving(&mut self, who: Handle, enabled: bool) -> Option<Handle> {
        self.online.get_mut(&who)?.receiving = enabled;
        if enabled {
            return None;
        }
        // Only pending *incoming* visits. Do not cancel a trip the player
        // requested, or one that the host has already accepted.
        let index = self.waiting.iter().position(|r| r.host.handle == who)?;
        let request = self.waiting.swap_remove(index);
        (request.created.elapsed() < TIMEOUT).then_some(request.guest.handle)
    }

    pub fn status(&mut self, who: Handle, dead: Option<bool>, spectator: Option<bool>) {
        if let Some(user) = self.online.get_mut(&who) {
            if let Some(value) = dead {
                user.dead = value;
            }
            if let Some(value) = spectator {
                user.spectator = value;
            }
            if user.dead || user.spectator {
                self.generation += 1;
                user.peer.generation = self.generation;
                self.waiting.retain(|r| !r.involves(who));
            }
        }
    }

    fn active(&self, who: Handle) -> Result<&Session, &'static str> {
        self.online
            .get(&who)
            .filter(|s| !s.dead && !s.spectator)
            .ok_or(UNAVAILABLE)
    }

    pub fn valid(&self, visit: Visit) -> bool {
        [visit.guest, visit.host]
            .iter()
            .all(|peer| self.active(peer.handle).is_ok_and(|s| s.peer == *peer))
    }

    fn by_name(&self, name: &str) -> Result<Peer, &'static str> {
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        {
            return Err(NAME);
        }
        let mut users = self
            .online
            .values()
            .filter(|s| s.name.eq_ignore_ascii_case(name));
        let user = users.next().ok_or(UNAVAILABLE)?;
        if users.next().is_some() {
            return Err("存在多个同名玩家，申请未生效。");
        }
        Ok(self.active(user.peer.handle)?.peer)
    }

    // Consume an answer exactly once, only for the named pair and direction.
    fn command(
        &mut self,
        action: u64,
        who: Handle,
        name: &str,
        now: Instant,
    ) -> Result<Visit, &'static str> {
        self.waiting
            .retain(|r| now.duration_since(r.created) < TIMEOUT);
        if action == CANCEL {
            if !name.is_empty() {
                return Err("用法：/tpacancel");
            }
            let index = self
                .waiting
                .iter()
                .position(|r| r.guest.handle == who)
                .ok_or(EXPIRED)?;
            return Ok(self.waiting.swap_remove(index));
        }
        let me = self.active(who)?.peer;
        let other = self.by_name(name)?;
        if me.uuid == other.uuid {
            return Err("不能向自己申请传送。");
        }
        if action == ACCEPT || action == DENY {
            let index = self
                .waiting
                .iter()
                .position(|r| r.host == me && r.guest == other)
                .ok_or(EXPIRED)?;
            return Ok(self.waiting.swap_remove(index));
        }
        if !self.online[&other.handle].receiving {
            return Err("对方已关闭传送申请。");
        }
        if self
            .waiting
            .iter()
            .any(|r| r.involves(who) || r.involves(other.handle))
        {
            return Err("你或对方已有待处理的申请，请先处理或取消。");
        }
        // The guest's name also has to resolve uniquely when the host replies.
        self.by_name(&self.online[&who].name)?;
        let recent =
            |last: Option<Instant>| last.is_some_and(|time| now.duration_since(time) < COOLDOWN);
        if recent(self.online[&who].last_request) || recent(self.online[&other.handle].last_prompt)
        {
            return Err("两次传送申请至少间隔 5 秒。");
        }
        self.online.get_mut(&who).unwrap().last_request = Some(now);
        self.online.get_mut(&other.handle).unwrap().last_prompt = Some(now);
        let visit = Visit {
            guest: me,
            host: other,
            created: now,
        };
        self.waiting.push(visit);
        Ok(visit)
    }
}

impl Essentials {
    pub fn toggle_requests(&self, who: Handle, arg: &str) -> Result<(), Status> {
        let api = self.api;
        let Ok(current) = receiving(api, who) else {
            self.requests.lock().unwrap().set_receiving(who, false);
            return api.message(who, INVALID_PREFERENCE);
        };
        let enabled = match arg {
            "" => current,
            "on" => true,
            "off" => false,
            _ => return api.message(who, "用法：/tpatoggle [on|off]"),
        };
        if enabled != current
            && RECEIVING
                .set(api, DataTarget::player(who), &i8::from(enabled))
                .is_err()
        {
            return api.message(who, "未能保存传送接收设置，当前状态不变。");
        }
        let cancelled = self.requests.lock().unwrap().set_receiving(who, enabled);
        if let Some(guest) = cancelled {
            let _ = api.message(guest, "对方已关闭传送申请，你的申请已取消。");
        }
        api.message(
            who,
            if enabled {
                "已开启接收传送申请。输入 /tpatoggle off 关闭。"
            } else {
                "已关闭接收传送申请。输入 /tpatoggle on 开启。"
            },
        )
    }

    fn eligible(&self, who: Handle) -> Option<abi::PlayerInfo> {
        self.api
            .player(who)
            .ok()
            .filter(|p| p.game_mode != 3 && self.api.health(who).is_ok_and(|h| h > 0.0))
    }

    pub fn host_ready(&self, visit: Visit, player: Handle, to: Place) -> bool {
        visit.host.handle == player
            && self
                .eligible(player)
                .is_some_and(|info| visit.host.matches(info) && Place::here(info) == Some(to))
    }

    pub fn tpa(&self, action: u64, who: Handle, name: &str) -> Result<(), Status> {
        let api = self.api;
        let Some(info) = self.eligible(who) else {
            return api.message(who, UNAVAILABLE);
        };
        let request = {
            let mut requests = self.requests.lock().unwrap();
            let trips = self.trips.lock().unwrap();
            let busy = |player| {
                trips.contains_key(&player)
                    || trips
                        .values()
                        .any(|t| t.visit.is_some_and(|v| v.host.handle == player))
            };
            let is_busy = busy(who) || requests.by_name(name).is_ok_and(|p| busy(p.handle));
            if matches!(action, ASK | ACCEPT) && is_busy {
                Err("你或对方正在传送，请稍后再试。")
            } else if !requests.active(who).is_ok_and(|s| s.peer.matches(info)) {
                Err(UNAVAILABLE)
            } else {
                requests
                    .command(action, who, name, Instant::now())
                    .map(|visit| (visit, requests.online[&visit.guest.handle].name.clone()))
            }
        };
        let (visit, guest_name) = match request {
            Ok(value) => value,
            Err(reason) => return api.message(who, reason),
        };
        let guest = visit.guest.handle;
        match action {
            ASK => {
                api.message(visit.host.handle, &format!("{guest_name} 想传送到你这里。30 秒内输入 /tpaccept {guest_name} 同意，或 /tpdeny {guest_name} 拒绝。"))?;
                api.message(who, "申请已发送，30 秒内有效。输入 /tpacancel 可撤回。")
            }
            DENY => {
                api.message(guest, "对方拒绝了你的传送申请。")?;
                api.message(who, "已拒绝传送申请。")
            }
            CANCEL => {
                api.message(visit.host.handle, "对方已撤回传送申请。")?;
                api.message(who, "已撤回传送申请。")
            }
            ACCEPT => {
                let Some(to) = Place::here(info).filter(|p| p.clear(api) == Ok(true)) else {
                    api.message(guest, "对方的位置暂时不适合落脚，申请已取消。")?;
                    return api.message(who, "此处不适合落脚，已取消传送。");
                };
                api.message(who, "已同意传送申请，请暂时留在原地。")?;
                api.message(guest, "对方已同意，正在检查落点。")?;
                self.start_trip(guest, visit.guest.uuid(), to, Some(visit))
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(id: u64) -> abi::PlayerInfo {
        abi::PlayerInfo {
            uuid: abi::Uuid { high: 0, low: id },
            ..Default::default()
        }
    }

    #[test]
    fn identity_cooldown_timeout_and_session_reuse() {
        let mut r = Requests::default();
        r.join(1, "Ada".into(), user(1), true);
        r.join(2, "Bob".into(), user(2), true);
        r.join(3, "Chris".into(), user(3), true);
        let t = Instant::now();
        for label in ["", "B", "@a", "@p", "Ada", "Bob Chris", "Bob 10 10 10"] {
            assert!(r.command(ASK, 1, label, t).is_err());
        }
        r.command(ASK, 1, "bOB", t).unwrap();
        for (action, who, other) in [
            (ASK, 3, "Bob"),
            (ASK, 1, "Chris"),
            (ASK, 2, "Ada"),
            (ACCEPT, 3, "Ada"),
            (ACCEPT, 2, "Chris"),
        ] {
            assert!(r.command(action, who, other, t).is_err());
        }
        r.command(DENY, 2, "Ada", t).unwrap();
        assert!(r.command(ASK, 1, "Bob", t).is_err());
        let t = t + COOLDOWN;
        r.command(ASK, 1, "Bob", t).unwrap();
        assert!(r.command(ACCEPT, 2, "Ada", t + TIMEOUT).is_err());
        let t = t + TIMEOUT;
        r.command(ASK, 1, "Bob", t).unwrap();
        r.leave(1);
        r.join(1, "Ada".into(), user(1), true);
        assert!(r.command(ACCEPT, 2, "Ada", t).is_err());
        let t = t + COOLDOWN;
        r.command(ASK, 1, "Bob", t).unwrap();
        let accepted = r.command(ACCEPT, 2, "Ada", t).unwrap();
        assert!(r.valid(accepted));
        assert!(r.command(ACCEPT, 2, "Ada", t).is_err());
        r.leave(2);
        r.join(2, "Bob".into(), user(2), true);
        assert!(!r.valid(accepted));
        r.join(3, "BOB".into(), user(3), true);
        assert!(r.command(ASK, 1, "Bob", t + COOLDOWN).is_err());
    }
}
