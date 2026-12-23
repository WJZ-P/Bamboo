//! Bamboo Lands: player-owned cuboids and direct block protection.

mod config;
mod store;

use bamboo_plugin::{Api, Event, EventData, Logger, Plugin, Registrar, Status, abi, export_plugin};
use config::Limits;
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};
use store::{Builder, Claim, ClaimEdit, Dimension, PlayerUuid, Point, Store};

const HELP: &str = "/res pos1 | pos2：选脚下方块；create <名字>：创建；info [名字]：查看；list：我的领地；trust | untrust <领地名> <玩家名>：授权或撤销建造；interact <名字> deny|allow：禁止或允许访客右键方块；remove <名字> 后 confirm：删除。";

#[derive(Default)]
struct Selection {
    points: [Option<(Dimension, Point)>; 2],
    pending: Option<(Claim, Instant)>,
}

struct Lands {
    api: Api,
    log: Logger,
    store: Store,
    // Command callbacks only own the sender's island. Keep a cross-island online
    // directory using the host's join and quit notifications.
    online: Mutex<HashMap<abi::Handle, Builder>>,
    selections: Mutex<HashMap<abi::Handle, Selection>>,
}

fn uuid(p: abi::PlayerInfo) -> PlayerUuid {
    [p.uuid.high, p.uuid.low]
}

fn underfoot(p: abi::PlayerInfo) -> Point {
    [
        p.x.floor() as i32,
        (p.y.ceil() as i32).saturating_sub(1),
        p.z.floor() as i32,
    ]
}

fn bounds(a: Point, b: Point) -> (Point, Point) {
    (
        std::array::from_fn(|i| a[i].min(b[i])),
        std::array::from_fn(|i| a[i].max(b[i])),
    )
}

// UseBlock reports the clicked cell before item use. The other checks use the
// final affected cell independently, not the click or the player's position.
fn protected_cell(data: &EventData<'_>) -> Option<(Dimension, Point)> {
    let (dim, pos) = match data {
        EventData::Break(dim, pos, _)
        | EventData::Place(dim, pos, _, _)
        | EventData::SignEdit(dim, pos, _, _) => (*dim, *pos),
        EventData::UseBlock(e) => (e.dimension, e.pos),
        EventData::BucketFill(e) => (e.dimension, e.pos),
        EventData::BucketEmpty(e) => (e.dimension, e.pos),
        _ => return None,
    };
    Some((Dimension::from_handle(dim)?, [pos.x, pos.y, pos.z]))
}

fn denied(claims: &[Claim], data: &EventData<'_>, actor: Option<PlayerUuid>) -> bool {
    let Some((dim, point)) = protected_cell(data) else {
        return false;
    };
    claims
        .iter()
        .find(|c| c.contains(dim, point))
        .is_some_and(|c| {
            (!matches!(data, EventData::UseBlock(_)) || c.deny_guest_interaction)
                && !actor.is_some_and(|id| c.allows(id))
        })
}

fn interaction_label(deny: bool) -> &'static str {
    if deny {
        "访客右键：禁止"
    } else {
        "访客右键：允许"
    }
}

impl Lands {
    fn execute(&self, player: abi::Handle, input: &str) -> String {
        let Ok(p) = self.api.player(player) else {
            return "暂时读不到玩家位置，请稍后再试。".into();
        };
        let Some(dim) = Dimension::from_handle(p.dimension) else {
            return "当前维度不支持领地。".into();
        };
        let id = uuid(p);
        let point = underfoot(p);
        let args: Vec<_> = input.split_whitespace().take(4).collect();
        match args.as_slice() {
            [key @ ("pos1" | "pos2")] => {
                let index = usize::from(*key == "pos2");
                let mut selections = self.selections.lock().unwrap();
                let selection = selections.entry(player).or_default();
                selection.points[index] = Some((dim, point));
                selection.pending = None;
                format!("已选第 {} 点：{} {point:?}", index + 1, dim.label())
            }
            ["create", name] => {
                let [Some((a_dim, a)), Some((b_dim, b))] = self
                    .selections
                    .lock()
                    .unwrap()
                    .get(&player)
                    .map(|s| s.points)
                    .unwrap_or_default()
                else {
                    return "请先用 /res pos1 和 /res pos2 选两个角。".into();
                };
                if dim != a_dim || dim != b_dim {
                    return "两个角和玩家必须在同一维度。".into();
                }
                let Ok(owner_name) = self.api.player_name(player) else {
                    return "暂时读不到玩家名，请稍后再试。".into();
                };
                let (min, max) = bounds(a, b);
                let claim = Claim {
                    name: name.to_string(),
                    dimension: dim,
                    owner: id,
                    owner_name,
                    trusted: Vec::new(),
                    deny_guest_interaction: false,
                    min,
                    max,
                };
                match self.store.create(claim) {
                    Ok(Ok(())) => {
                        self.selections.lock().unwrap().remove(&player);
                        format!("已创建领地 {name}：{} {min:?} 至 {max:?}。", dim.label())
                    }
                    Ok(Err(reason)) => reason.into(),
                    Err(e) => self.write_error(e),
                }
            }
            ["info"] | ["info", _] => self.store.read(|claims| {
                claims
                    .iter()
                    .find(|c| match args.get(1) {
                        Some(name) => c.dimension == dim && c.name.eq_ignore_ascii_case(name),
                        None => c.contains(dim, point),
                    })
                    .map_or_else(
                        || "没有找到领地。".into(),
                        |c| {
                            let mut info = format!(
                                "{} · {} · 领主 {} · {:?} 至 {:?} · 保护放置、挖掘、用桶和告示牌文字 · {}",
                                c.name,
                                dim.label(),
                                c.owner_name,
                                c.min,
                                c.max,
                                interaction_label(c.deny_guest_interaction)
                            );
                            if c.owner == id {
                                let names = c
                                    .trusted
                                    .iter()
                                    .map(|p| p.name.as_str())
                                    .collect::<Vec<_>>();
                                info.push_str(" · 已授权（登记名）：");
                                info.push_str(&names.join("、"));
                                if names.is_empty() {
                                    info.push('无');
                                }
                            } else if c.allows(id) {
                                info.push_str(" · 你可以建造");
                            }
                            info
                        },
                    )
            }),
            [action @ ("trust" | "untrust" | "interact"), name, target] => {
                let (change, reply) = if *action == "interact" {
                    let deny = match *target {
                        "deny" => true,
                        "allow" => false,
                        _ => return "用法：/res interact <名字> deny|allow".into(),
                    };
                    (
                        ClaimEdit::DenyGuestInteraction(deny),
                        format!("{name} · {}。", interaction_label(deny)),
                    )
                } else if *action == "trust" {
                    let online = self.online.lock().unwrap();
                    let mut matches = online
                        .values()
                        .filter(|p| p.name.eq_ignore_ascii_case(target));
                    let Some(builder) = matches.next() else {
                        return "找不到这位在线玩家，请输入完整玩家名。".into();
                    };
                    if matches.next().is_some() {
                        return "有多个同名玩家，未授权。".into();
                    }
                    (
                        ClaimEdit::Trust(builder.clone()),
                        format!("已授权 {} 在 {name} 建造、用桶、修改告示牌文字和右键方块。", builder.name),
                    )
                } else {
                    (
                        ClaimEdit::Revoke(target),
                        format!("已撤销 {target} 在 {name} 的建造权限。"),
                    )
                };
                match self.store.edit_owned(id, dim, name, change) {
                    Ok(Ok(())) => reply,
                    Ok(Err(reason)) => reason.into(),
                    Err(e) => self.write_error(e),
                }
            }
            ["list"] => self.store.read(|claims| {
                let names: Vec<_> = claims
                    .iter()
                    .filter(|c| c.owner == id)
                    .map(|c| format!("{}（{}）", c.name, c.dimension.label()))
                    .collect();
                if names.is_empty() {
                    "你还没有领地。".into()
                } else {
                    names.join("、")
                }
            }),
            ["remove", name] => {
                let target = self.store.read(|claims| {
                    claims
                        .iter()
                        .find(|c| {
                            c.dimension == dim && c.owner == id && c.name.eq_ignore_ascii_case(name)
                        })
                        .cloned()
                });
                let mut selections = self.selections.lock().unwrap();
                let selection = selections.entry(player).or_default();
                selection.pending = target.map(|c| (c, Instant::now()));
                if selection.pending.is_some() {
                    format!(
                        "要删除{}的领地 {name} 吗？请在 30 秒内输入 /res confirm。",
                        dim.label()
                    )
                } else {
                    "本维度没有属于你的这块领地。".into()
                }
            }
            ["confirm"] => {
                let pending = self
                    .selections
                    .lock()
                    .unwrap()
                    .get_mut(&player)
                    .and_then(|s| s.pending.take());
                let Some((claim, _)) = pending.filter(|(c, t)| {
                    c.owner == id && c.dimension == dim && t.elapsed() < Duration::from_secs(30)
                }) else {
                    return "没有待确认的删除操作，或确认已过期。".into();
                };
                match self.store.remove(&claim) {
                    Ok(Ok(())) => format!("已删除领地 {}。", claim.name),
                    Ok(Err(reason)) => reason.into(),
                    Err(e) => self.write_error(e),
                }
            }
            _ => format!("{HELP}\n{}", self.store.limits.summary()),
        }
    }

    fn write_error(&self, e: std::io::Error) -> String {
        self.log.log(abi::LOG_ERROR, &format!("lands.json: {e}"));
        "保存异常，请用 /res list 核对结果并联系服主检查日志。".into()
    }
}

impl Plugin for Lands {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        let log = reg.logger();
        let (limits, notes) = Limits::load(reg.plugin_dir()).unwrap_or_else(|e| {
            log.log(
                abi::LOG_ERROR,
                &format!(
                    "bamboo_lands 的配置读取失败：{e}。本次采用默认新建上限，旧领地继续受保护。"
                ),
            );
            (Limits::default(), Vec::new())
        });
        for note in notes {
            log.log(abi::LOG_WARN, &note);
        }
        let store = Store::open(reg.plugin_dir(), limits).map_err(|e| {
            log.log(abi::LOG_ERROR, &format!("无法打开领地数据：{e}"));
            Status::INVALID
        })?;
        reg.command("res", 0, 0)?;
        reg.event(abi::PLAYER_JOIN, abi::NORMAL, false, 0)?;
        reg.event(abi::PLAYER_QUIT, abi::NORMAL, false, 0)?;
        for kind in [
            abi::BLOCK_BREAK,
            abi::BLOCK_PLACE,
            abi::USE_BLOCK,
            abi::BUCKET_FILL,
            abi::BUCKET_EMPTY,
            abi::SIGN_EDIT,
        ] {
            reg.event(kind, abi::HIGHEST, true, 0)?;
        }
        Ok(Self {
            api: reg.api(),
            log,
            store,
            online: Mutex::default(),
            selections: Mutex::default(),
        })
    }

    fn on_enable(&self) -> Status {
        self.log.log(abi::LOG_INFO, "Bamboo Lands enabled")
    }

    fn on_disable(&self) -> Status {
        Status::OK
    }

    fn on_command(&self, player: abi::Handle, input: &str, _: u64) -> Result<(), Status> {
        if player == 0 {
            self.log.log(abi::LOG_INFO, "/res 仅供玩家使用。");
            return Ok(());
        }
        let reply = self.execute(player, input);
        self.api.message(player, &reply)
    }

    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        match event.data {
            EventData::Join => {
                if let (Ok(p), Ok(name)) = (
                    self.api.player(event.player),
                    self.api.player_name(event.player),
                ) {
                    self.online.lock().unwrap().insert(
                        event.player,
                        Builder {
                            uuid: uuid(p),
                            name,
                        },
                    );
                }
                return Ok(());
            }
            EventData::Quit => {
                self.online.lock().unwrap().remove(&event.player);
                self.selections.lock().unwrap().remove(&event.player);
                return Ok(());
            }
            _ => {}
        }
        let actor = self.api.player(event.player).ok().map(uuid);
        if self.store.read(|claims| denied(claims, &event.data, actor)) {
            event.set_cancelled(true);
            // The SDK copies the cancellation bit back only if this callback succeeds.
            if event.player != 0 {
                let message = if matches!(event.data, EventData::UseBlock(_)) {
                    "领主已禁止访客右键这块领地内的方块。"
                } else {
                    "这里是其他玩家的领地，请先向领主申请建造权限。"
                };
                let _ = self.api.message(event.player, message);
            }
        }
        Ok(())
    }
}

export_plugin!(Lands, static_when = test);

#[cfg(test)]
mod tests;
