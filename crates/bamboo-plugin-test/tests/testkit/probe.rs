//! 一条命令做一件插件能做的事，再把要看的事件订上。
//! One command per thing a plugin can do, plus subscriptions to the events tests look for.
use bamboo_plugin::*;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// `hang` 一直转到它为真。 / `hang` spins until this is true.
pub static RELEASE: AtomicBool = AtomicBool::new(false);
/// `async` 的后台任务等它为真。 / The background task of `async` waits for this.
pub static FINISH: AtomicBool = AtomicBool::new(false);
/// `async` 做完以后回到世界里跑的任务。 / The task `async` runs back in the world.
const BACK: u64 = 7;

pub struct Probe {
    api: Api,
    logger: Logger,
}

const DIALOG: &str = r#"{
    "type": "minecraft:multi_action",
    "title": "Order",
    "inputs": [
        {"type": "minecraft:text", "key": "name", "label": "Name", "initial": "nobody"},
        {"type": "minecraft:number_range", "key": "count", "label": "Count", "start": 1, "end": 9, "initial": 2},
        {"type": "minecraft:boolean", "key": "gift", "label": "Gift"},
        {"type": "minecraft:single_option", "key": "size", "label": "Size",
         "options": [{"id": "small"}, {"id": "large", "initial": true}]}
    ],
    "actions": [
        {"label": "Say", "action": {"type": "minecraft:dynamic/run_command", "template": "/probe:do say $(name) x$(count) $(gift) $(size)"}}
    ]
}"#;

impl Probe {
    fn act(&self, player: abi::Handle, input: &str) -> Result<(), Status> {
        let api = self.api;
        let (verb, rest) = input.split_once(' ').unwrap_or((input, ""));
        let here = || {
            let me = api.player(player)?;
            Ok::<_, Status>(abi::Location {
                dimension: 0,
                x: me.x,
                y: me.y,
                z: me.z,
            })
        };
        match verb {
            "say" => api.message(player, rest),
            "sayto" => {
                let (name, text) = rest.split_once(' ').ok_or(Status::INVALID)?;
                api.message(api.find_player(name)?.player, text)
            }
            "bar" => api.action_bar(player, rest),
            "title" => {
                let times = TitleTimes {
                    fade_in: 1,
                    stay: 2,
                    fade_out: 3,
                };
                api.title_json(player, Some("\"Big\""), Some("\"small\""), times)?;
                api.clear_title(player, false)
            }
            "boss" => {
                use BossBarEdit::*;
                for edit in [
                    Create("\"Dragon\""),
                    Color(2),
                    Style(1),
                    Progress(0.25),
                    Viewer(player, true),
                ] {
                    api.edit_boss_bar("probe:boss", edit)?;
                }
                Ok(())
            }
            "bossnext" => {
                api.edit_boss_bar("probe:boss", BossBarEdit::Title("\"Angry\""))?;
                api.edit_boss_bar("probe:boss", BossBarEdit::Progress(0.5))
            }
            "bossgone" => api.edit_boss_bar("probe:boss", BossBarEdit::Remove),
            "show" => {
                let at = here()?;
                let point = |x: f64, count| abi::ParticlePoint {
                    x,
                    y: -58.0,
                    z: 3.5,
                    dx: 0.5,
                    dy: 0.25,
                    dz: 0.0,
                    speed: 0.125,
                    count,
                    reserved: 0,
                };
                let all = [point(1.25, 3), point(2.0, 300)];
                api.particles_at(0, "minecraft:flame", &all[..1], None, true)?;
                let dust = "minecraft:dust{color:[1.0,0.5,0.25],scale:2.0}";
                api.particles_at(0, dust, &all[1..], None, false)?;
                api.sound_at(at, "minecraft:entity.pig.ambient", 7, 0.5, 1.5, None)?;
                api.sound_at(at, "probe:ding", 4, 1.0, 1.0, None)?;
                api.set_cooldown(player, "minecraft:stick", 40)?;
                api.add_effect(
                    player,
                    abi::MobEffect {
                        id: api.registry_id(abi::REGISTRY_EFFECT, "minecraft:speed")?,
                        duration: 200,
                        amplifier: 1,
                        ambient: 0,
                        particles: 1,
                        icon: 1,
                    },
                )?;
                let up = abi::Velocity {
                    x: 0.0,
                    y: 0.5,
                    z: 0.0,
                };
                api.push(DataTarget::player(player), up)
            }
            "sidebar" if rest == "off" => api.set_sidebar(player, None, &[]),
            "sidebar" => {
                let lines: Vec<_> = rest.split(' ').map(|word| format!("\"{word}\"")).collect();
                let lines: Vec<_> = lines.iter().map(String::as_str).collect();
                api.set_sidebar(player, Some("\"Board\""), &lines)
            }
            "scores" => {
                use ScoreboardEdit::*;
                for edit in [
                    AddObjective("kills", "dummy", Some("\"Kills\"")),
                    SetScore("kills", "Alice", 3),
                    SetScore("kills", "zed", 9),
                    SetScore("kills", "gone", 1),
                    AddTeam("red", None),
                    Prefix("red", "\"[R] \""),
                    Suffix("red", "\"!\""),
                    Join("red", "Alice"),
                    Display(1, Some("kills")),
                    ResetScore("kills", "gone"),
                ] {
                    api.edit_scoreboard(edit)?;
                }
                Ok(())
            }
            "window" => {
                let mut slots = vec![Slot::EMPTY; 27];
                let id = |name| api.registry_id(abi::REGISTRY_ITEM, name);
                slots[13] = Slot::button(api.new_item(id("minecraft:compass")?, 1)?);
                let window = Window {
                    title: "\"Shop\"",
                    kind: abi::WINDOW_CHEST,
                    flags: 0,
                    slots: &slots,
                    user: 5,
                };
                api.open_window(player, window).map(drop)
            }
            "dialog" => api.show_dialog(player, DIALOG),
            "hide" => {
                let other = api.find_player(rest)?.player;
                api.hide_from(player, DataTarget::player(other))
            }
            "kick" => api.kick(player, rest),
            "warp" => {
                let mut at = here()?;
                at.x += 3.0;
                api.request_teleport(player, at, 90.0, 10.0, 0)
            }
            "log" => {
                self.logger.log(abi::LOG_INFO, rest);
                self.logger.log(abi::LOG_DEBUG, "details");
                Ok(())
            }
            "refuse" => Err(Status::REFUSED),
            "missing" => api.message(987_654, "nobody"),
            "panic" => panic!("probe gives up"),
            "hang" => {
                while !RELEASE.load(Relaxed) {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                Ok(())
            }
            "async" => api.run_async(player << 8),
            _ => Err(Status::INVALID),
        }
    }
}

impl Plugin for Probe {
    fn on_load(registrar: &Registrar) -> Result<Self, Status> {
        registrar.command("do", 0, 0)?;
        for kind in [
            abi::PLAYER_CHAT,
            abi::PLAYER_COMMAND,
            abi::USE_AIR,
            abi::USE_BLOCK,
            abi::USE_ENTITY,
            abi::PLAYER_ATTACK_ENTITY,
            abi::PLAYER_HURT,
            abi::PLAYER_ANIMATION,
            abi::PLAYER_TOGGLE,
            abi::PLAYER_INPUT,
            abi::HELD_SLOT_CHANGE,
            abi::ITEM_DROP,
            abi::PLAYER_SWAP_HANDS,
            abi::PLAYER_STOP_USING_ITEM,
            abi::BLOCK_BREAK,
            abi::ENTITY_RIDE,
            abi::CHANGE_GAME_MODE,
            abi::MOVE_BLOCK,
            abi::WINDOW_CLICK,
            abi::WINDOW_CLOSE,
            abi::PRE_LOGIN,
            abi::SERVER_LIST_PING,
        ] {
            registrar.event(kind, abi::NORMAL, false, 0)?;
        }
        registrar.event(abi::CONSOLE_COMMAND, abi::NORMAL, false, 0)?;
        Ok(Self {
            api: registrar.api(),
            logger: registrar.logger(),
        })
    }

    fn on_command(&self, player: abi::Handle, input: &str, _: u64) -> Result<(), Status> {
        self.act(player, input)
    }

    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let api = self.api;
        match event.data {
            EventData::ConsoleCommand("forbidden") => {
                event.set_cancelled(true);
            }
            EventData::PreLogin {
                name: "Mallory", ..
            } => event.deny_login("not you")?,
            EventData::PreLogin { address, .. } if address.starts_with("10.") => {
                event.deny_login("not from there")?;
            }
            EventData::ServerListPing(_) => {
                let mut list = event.server_list()?;
                list.motd = format!("{} for {}", list.motd, list.online);
                list.max = Some(77);
                event.set_server_list(&list)?;
            }
            EventData::WindowClick(click) => {
                api.message(event.player, &format!("slot {}", click.slot))?;
            }
            EventData::MoveBlock(step) if step.to.x.floor() == 12.0 => {
                event.set_cancelled(true);
            }
            _ => {}
        }
        Ok(())
    }

    fn on_task(&self, _: abi::Handle, user: u64) -> Result<(), Status> {
        let player = user >> 8;
        if user & 0xff == BACK {
            return self.api.message(player, "computed");
        }
        while !FINISH.load(Relaxed) {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        self.api.run_global(1, player << 8 | BACK)
    }
}

export_plugin!(Probe, static_when = test);
