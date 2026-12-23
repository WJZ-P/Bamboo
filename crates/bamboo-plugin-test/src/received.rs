//! 假客户端收到的包，常用的有类型。 / Packets a fake client received, the common ones typed.

use crate::{
    Text,
    screen::{BossBar, Score},
    wire::{Wire, translated},
};
use mc_bamboo_data::{packets::play::clientbound as id, registries};
use serde_json::Value;
use std::fmt;
use uuid::Uuid;

/// 服务端发给玩家的一样东西，按收到的顺序。没有专门类型的都是 [`Received::Raw`]。
/// 以后会加新的种类，`match` 要留 `_`。
///
/// One thing the server sent a player, in arrival order. Anything without a type of its own is
/// [`Received::Raw`]. New kinds will be added, so a `match` needs a `_` arm.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Received {
    /// 聊天栏里的一行：系统消息或玩家聊天，写法和玩家看到的一样。
    /// A line in the chat box: a system message or player chat, worded as the player sees it.
    Line(Text),
    /// 快捷栏上方的动作栏。 / The action bar above the hotbar.
    ActionBar(Text),
    /// 标题。 / Title.
    Title(Text),
    /// 副标题。 / Subtitle.
    Subtitle(Text),
    /// 标题的渐入、停留、渐出刻数。 / Fade-in, stay and fade-out ticks of titles.
    TitleTimes {
        fade_in: i32,
        stay: i32,
        fade_out: i32,
    },
    /// 清掉标题。 / Titles cleared.
    TitleCleared,
    /// 一条 Boss 栏变成了这样，`None` 是收走了。
    /// A boss bar as it looks after this change, or `None` once removed.
    BossBar { id: Uuid, bar: Option<BossBar> },
    /// 粒子。带参数的粒子只给名字。 / Particles. Options of parameterised ones are left out.
    Particles {
        name: &'static str,
        position: [f64; 3],
        spread: [f32; 3],
        speed: f32,
        count: i32,
        forced: bool,
    },
    /// 一个位置上的声音；`source` 是音量分类，如 `player`。
    /// A sound at a position; `source` is its volume category, such as `player`.
    Sound {
        name: String,
        source: &'static str,
        position: [f64; 3],
        volume: f32,
        pitch: f32,
    },
    /// 跟着实体走的声音。 / A sound that follows an entity.
    EntitySound {
        name: String,
        source: &'static str,
        entity: i32,
        volume: f32,
        pitch: f32,
    },
    /// 停掉声音，`None` 是全部。 / Sounds stopped; `None` stops all.
    SoundStopped(Option<String>),
    /// 物品冷却，0 是结束。 / An item cooldown; 0 ends it.
    Cooldown { group: String, ticks: i32 },
    /// 实体身上的药水效果，等级从 0 算，-1 刻是无限。
    /// A mob effect on an entity. The amplifier counts from 0; -1 ticks is infinite.
    Effect {
        entity: i32,
        name: &'static str,
        amplifier: i32,
        ticks: i32,
    },
    /// 药水效果没了。 / A mob effect ended.
    EffectRemoved { entity: i32, name: &'static str },
    /// 计分项；`title` 为空是删掉了。 / An objective, removed when `title` is `None`.
    Objective { name: String, title: Option<Text> },
    /// 一行分数；`score` 为空是删掉了，这时 `objective` 为空表示全部计分项。
    /// One score, removed when `score` is `None`; `objective` is then empty for all objectives.
    Score {
        objective: String,
        owner: String,
        score: Option<Score>,
    },
    /// 某个显示位换成这个计分项；1 是右侧任务栏。 / A display slot's objective; 1 is the sidebar.
    DisplaySlot { slot: i32, objective: String },
    /// Tab 列表的页眉和页脚。 / Header and footer of the player list.
    TabHeader { header: Text, footer: Text },
    /// 玩家自己被传送。相对的轴已经在 `relative` 里标出（x=1、y=2、z=4、yaw=8、pitch=16）。
    /// The player was moved. Bits of `relative` mark deltas (x=1, y=2, z=4, yaw=8, pitch=16).
    Teleport {
        position: [f64; 3],
        yaw: f32,
        pitch: f32,
        relative: i32,
    },
    /// 实体的速度，击退也走这里。 / An entity's velocity, including knockback.
    Velocity { entity: i32, velocity: [f64; 3] },
    /// 爆炸，`knockback` 是推这名玩家的速度。 / An explosion; `knockback` pushes this player.
    Explosion {
        center: [f64; 3],
        radius: f32,
        knockback: Option<[f64; 3]>,
    },
    /// 受了伤。`cause` 是算在谁头上（射箭的人），`direct` 是碰到他的东西（箭），都是网络编号。
    /// Something was hurt. `cause` is who is to blame, such as the archer, and `direct` what
    /// touched it, such as the arrow, both as network ids.
    Hurt {
        entity: i32,
        cause: Option<i32>,
        direct: Option<i32>,
    },
    /// 实体事件，35 是图腾动画。 / An entity event; 35 is the totem animation.
    EntityEvent { entity: i32, event: u8 },
    /// 看得见一个实体了。 / An entity came into view.
    EntityShown {
        entity: i32,
        uuid: Uuid,
        kind: &'static str,
        position: [f64; 3],
    },
    /// 这些实体看不见了。 / These entities left view.
    EntitiesHidden(Vec<i32>),
    /// 打开了菜单，内容见 [`World::menu`](crate::World::menu)。
    /// A menu opened; see [`World::menu`](crate::World::menu) for its contents.
    MenuOpened { kind: &'static str, title: Text },
    /// 服务端关了菜单。 / The server closed the menu.
    MenuClosed,
    /// 对话框。 / A dialog.
    Dialog(Value),
    /// 服务端收走对话框。 / The server cleared the dialog.
    DialogCleared,
    /// 死亡界面和上面的话。 / The death screen and its message.
    DeathScreen(Text),
    /// 被踢出去的原因。 / Why the player was disconnected.
    Kicked(Text),
    /// 其余的包：编号见 [`packets`](crate::packets)，`body` 是编号之后的内容。
    /// Any other packet: `id` is from [`packets`](crate::packets), `body` is what follows it.
    Raw { id: i32, body: Body },
}

impl Received {
    /// 聊天栏的一行压成的文字。 / The plain words of a chat line.
    pub fn line(&self) -> Option<String> {
        match self {
            Self::Line(text) => Some(text.plain()),
            _ => None,
        }
    }
}

/// 包体。调试输出只写长度和开头，免得一个区块刷满屏幕。
/// A packet body. Debug output shows its length and first bytes, so a chunk does not flood the
/// screen.
#[derive(Clone, PartialEq, Eq)]
pub struct Body(pub Vec<u8>);

impl fmt::Debug for Body {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const SHOWN: usize = 16;
        write!(f, "{} bytes", self.0.len())?;
        for (index, byte) in self.0.iter().take(SHOWN).enumerate() {
            write!(f, "{}{byte:02x}", if index == 0 { ": " } else { " " })?;
        }
        f.write_str(if self.0.len() > SHOWN { " .." } else { "" })
    }
}

fn source(index: i32) -> &'static str {
    const NAMES: [&str; 11] = [
        "master", "music", "record", "weather", "block", "hostile", "neutral", "player", "ambient",
        "voice", "ui",
    ];
    let index = usize::try_from(index).unwrap_or(usize::MAX);
    NAMES.get(index).copied().unwrap_or("unknown")
}

fn sound(wire: &mut Wire<'_>) -> Option<String> {
    let id = wire.varint()?;
    if id == 0 {
        let name = wire.string()?;
        wire.optional(Wire::float)?;
        return Some(name);
    }
    let sound = mc_bamboo_data::SOUND_EVENTS.get(usize::try_from(id - 1).ok()?)?;
    Some(sound.name.to_owned())
}

/// 选项有多长只有粒子自己知道，从后往前认：末尾一个字节的随机方式，前面是数量，再往前是定长的。
/// Only each particle knows how long its options are, so read backwards: one byte of
/// randomisation, the count before it, and fixed-size fields before that.
fn particles(body: &[u8]) -> Option<Received> {
    const FIXED: usize = 2 + 3 * 8 + 6 * 4;
    let name = registries::particle_type::name_of(Wire(body).varint()?)?;
    let end = body.len().checked_sub(1)?;
    (1..=5).find_map(|width| {
        let start = end.checked_sub(width)?;
        let mut tail = Wire(&body[start..end]);
        let count = tail.varint().filter(|_| tail.0.is_empty())?;
        let mut wire = Wire(&body[start.checked_sub(FIXED).filter(|&at| at > 0)?..start]);
        let forced = wire.get(|r| r.u8()).filter(|&b| b < 2)? == 1;
        wire.get(|r| r.u8()).filter(|&b| b < 2)?;
        let position = wire.vector()?;
        let spread = [wire.float()?, wire.float()?, wire.float()?];
        let speed = wire.float()?;
        let sane = position.iter().all(|v| v.is_finite() && v.abs() < 1e8)
            && spread
                .iter()
                .chain([&speed])
                .all(|v| v.is_finite() && v.abs() < 1e6);
        sane.then_some(Received::Particles {
            name,
            position,
            spread,
            speed,
            count,
            forced,
        })
    })
}

/// 聊天类型把发送者、对象和内容拼成一行。 / Compose a line from its chat type.
fn decorated(wire: &mut Wire<'_>, content: Value) -> Option<Text> {
    let kind = wire.varint()?;
    let mut key = String::new();
    let mut order: Vec<i32> = Vec::new();
    if kind == 0 {
        key = wire.string()?;
        order = wire.list(Wire::varint)?;
        wire.json()?;
        wire.string()?;
        wire.list(Wire::varint)?;
        wire.json()?;
    }
    let sender = wire.json()?;
    let target = wire.optional(Wire::json)?.unwrap_or_default();
    if kind != 0 {
        let (name, parameters): (_, &[i32]) = match registries::chat_type::name_of(kind - 1) {
            Some("minecraft:say_command") => ("chat.type.announcement", &[0, 2]),
            Some("minecraft:emote_command") => ("chat.type.emote", &[0, 2]),
            Some("minecraft:msg_command_incoming") => {
                ("commands.message.display.incoming", &[0, 2])
            }
            Some("minecraft:msg_command_outgoing") => {
                ("commands.message.display.outgoing", &[1, 2])
            }
            Some("minecraft:team_msg_command_incoming") => ("chat.type.team.text", &[1, 0, 2]),
            Some("minecraft:team_msg_command_outgoing") => ("chat.type.team.sent", &[1, 0, 2]),
            _ => ("chat.type.text", &[0, 2]),
        };
        key.push_str(name);
        order.extend(parameters);
    }
    let with = order
        .iter()
        .map(|parameter| match parameter {
            0 => sender.clone(),
            1 => target.clone(),
            _ => content.clone(),
        })
        .collect();
    Some(Text::new(translated(&key, with)))
}

fn player_chat(wire: &mut Wire<'_>) -> Option<Text> {
    const SIGNATURE: usize = 256;
    wire.varint()?;
    wire.uuid()?;
    wire.varint()?;
    wire.optional(|w| w.get(|r| r.bytes(SIGNATURE).map(drop)))?;
    let content = wire.string()?;
    wire.get(|r| Ok((r.i64()?, r.i64()?)))?;
    wire.list(|w| {
        if w.varint()? == 0 {
            w.get(|r| r.bytes(SIGNATURE).map(drop))?;
        }
        Some(())
    })?;
    let unsigned = wire.optional(Wire::json)?;
    if wire.varint()? == 2 {
        wire.list(|w| w.get(|r| r.i64()))?;
    }
    decorated(wire, unsigned.unwrap_or(Value::String(content)))
}

/// Boss 栏的包只写改了的那一项，要对着原来的样子算。
/// A boss bar packet carries only what changed, applied to the bar it had.
fn boss_bar(wire: &mut Wire<'_>, find: impl FnOnce(Uuid) -> Option<BossBar>) -> Option<Received> {
    const COLORS: [&str; 7] = ["pink", "blue", "red", "green", "yellow", "purple", "white"];
    const NOTCHES: [u8; 5] = [0, 6, 10, 12, 20];
    let id = wire.uuid()?;
    let action = wire.varint()?;
    let style = |wire: &mut Wire<'_>, bar: &mut BossBar| {
        bar.color = COLORS.get(usize::try_from(wire.varint()?).ok()?)?;
        bar.notches = *NOTCHES.get(usize::try_from(wire.varint()?).ok()?)?;
        Some(())
    };
    if action == 1 {
        return Some(Received::BossBar { id, bar: None });
    }
    let mut bar = match action {
        0 => BossBar {
            id,
            title: wire.text()?,
            progress: wire.float()?,
            color: COLORS[0],
            notches: 0,
        },
        _ => find(id)?,
    };
    match action {
        0 | 4 => style(wire, &mut bar)?,
        2 => bar.progress = wire.float()?,
        3 => bar.title = wire.text()?,
        _ => {}
    }
    Some(Received::BossBar { id, bar: Some(bar) })
}

/// 把一个包读成有类型的样子。`find` 给出 Boss 栏现在的样子。
/// Read a packet into its typed form. `find` gives a boss bar's current state.
pub(crate) fn decode(
    packet: i32,
    body: &[u8],
    find: impl FnOnce(Uuid) -> Option<BossBar>,
) -> Option<Received> {
    let mut wire = Wire(body);
    let effect = |id| registries::mob_effect::name_of(id);
    Some(match packet {
        id::SYSTEM_CHAT => {
            let text = wire.text()?;
            if wire.bool()? {
                Received::ActionBar(text)
            } else {
                Received::Line(text)
            }
        }
        id::PLAYER_CHAT => Received::Line(player_chat(&mut wire)?),
        id::DISGUISED_CHAT => {
            let content = wire.json()?;
            Received::Line(decorated(&mut wire, content)?)
        }
        id::SET_ACTION_BAR_TEXT => Received::ActionBar(wire.text()?),
        id::SET_TITLE_TEXT => Received::Title(wire.text()?),
        id::SET_SUBTITLE_TEXT => Received::Subtitle(wire.text()?),
        id::SET_TITLES_ANIMATION => {
            let [fade_in, stay, fade_out] = wire.get(|r| Ok([r.i32()?, r.i32()?, r.i32()?]))?;
            Received::TitleTimes {
                fade_in,
                stay,
                fade_out,
            }
        }
        id::CLEAR_TITLES => Received::TitleCleared,
        id::BOSS_EVENT => boss_bar(&mut wire, find)?,
        id::LEVEL_PARTICLES => particles(body)?,
        id::SOUND => {
            let name = sound(&mut wire)?;
            let source = source(wire.varint()?);
            let at = wire.get(|r| Ok([r.i32()?, r.i32()?, r.i32()?]))?;
            Received::Sound {
                name,
                source,
                position: at.map(|v| f64::from(v) / 8.0),
                volume: wire.float()?,
                pitch: wire.float()?,
            }
        }
        id::SOUND_ENTITY => Received::EntitySound {
            name: sound(&mut wire)?,
            source: source(wire.varint()?),
            entity: wire.varint()?,
            volume: wire.float()?,
            pitch: wire.float()?,
        },
        id::STOP_SOUND => {
            let flags = wire.byte()?;
            if flags & 1 != 0 {
                wire.varint()?;
            }
            Received::SoundStopped(match flags & 2 {
                0 => None,
                _ => Some(wire.string()?),
            })
        }
        id::COOLDOWN => Received::Cooldown {
            group: wire.string()?,
            ticks: wire.varint()?,
        },
        id::UPDATE_MOB_EFFECT => Received::Effect {
            entity: wire.varint()?,
            name: effect(wire.varint()?)?,
            amplifier: wire.varint()?,
            ticks: wire.varint()?,
        },
        id::REMOVE_MOB_EFFECT => Received::EffectRemoved {
            entity: wire.varint()?,
            name: effect(wire.varint()?)?,
        },
        id::SET_OBJECTIVE => Received::Objective {
            name: wire.string()?,
            title: match wire.byte()? {
                1 => None,
                _ => Some(wire.text()?),
            },
        },
        id::SET_SCORE => {
            let owner = wire.string()?;
            Received::Score {
                owner,
                objective: wire.string()?,
                score: Some(Score {
                    value: wire.varint()?,
                    text: wire.optional(Wire::text)?,
                }),
            }
        }
        id::RESET_SCORE => Received::Score {
            owner: wire.string()?,
            objective: wire.optional(Wire::string)?.unwrap_or_default(),
            score: None,
        },
        id::SET_DISPLAY_OBJECTIVE => Received::DisplaySlot {
            slot: wire.varint()?,
            objective: wire.string()?,
        },
        id::TAB_LIST => Received::TabHeader {
            header: wire.text()?,
            footer: wire.text()?,
        },
        id::PLAYER_POSITION => {
            wire.varint()?;
            let position = wire.vector()?;
            wire.vector()?;
            Received::Teleport {
                position,
                yaw: wire.float()?,
                pitch: wire.float()?,
                relative: wire.get(|r| r.i32())?,
            }
        }
        id::SET_ENTITY_MOTION => {
            let entity = wire.varint()?;
            let v = wire.get(|r| r.lp_vec3())?;
            Received::Velocity {
                entity,
                velocity: [v.x, v.y, v.z],
            }
        }
        id::EXPLODE => {
            let center = wire.vector()?;
            let radius = wire.float()?;
            wire.get(|r| r.i32())?;
            Received::Explosion {
                center,
                radius,
                knockback: wire.optional(Wire::vector)?,
            }
        }
        id::DAMAGE_EVENT => {
            let entity = wire.varint()?;
            wire.varint()?;
            // 编号加一，0 是没有。 / Ids plus one, 0 for none.
            let id = |id: i32| (id > 0).then(|| id - 1);
            Received::Hurt {
                entity,
                cause: id(wire.varint()?),
                direct: id(wire.varint()?),
            }
        }
        id::ENTITY_EVENT => Received::EntityEvent {
            entity: wire.get(|r| r.i32())?,
            event: wire.byte()?,
        },
        id::ADD_ENTITY => Received::EntityShown {
            entity: wire.varint()?,
            uuid: wire.uuid()?,
            kind: registries::entity_type::name_of(wire.varint()?)?,
            position: wire.vector()?,
        },
        id::REMOVE_ENTITIES => Received::EntitiesHidden(wire.list(Wire::varint)?),
        id::OPEN_SCREEN => {
            wire.varint()?;
            Received::MenuOpened {
                kind: registries::menu::name_of(wire.varint()?)?,
                title: wire.text()?,
            }
        }
        id::CONTAINER_CLOSE => Received::MenuClosed,
        // 0 是内联的对话框，别的是注册表编号。 / 0 is an inline dialog, others a registry id.
        id::SHOW_DIALOG if body.first() == Some(&0) => {
            wire.varint()?;
            Received::Dialog(wire.json()?)
        }
        id::CLEAR_DIALOG => Received::DialogCleared,
        id::PLAYER_COMBAT_KILL => {
            wire.varint()?;
            Received::DeathScreen(wire.text()?)
        }
        id::DISCONNECT => Received::Kicked(wire.text()?),
        _ => return None,
    })
}
