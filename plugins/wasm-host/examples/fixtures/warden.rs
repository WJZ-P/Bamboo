//! 测试用：1.4 的登录结论、隐身、名牌、改聊天和公告、告示牌、运行命令、权限提供者和出错原因。
//! Test fixture: login verdicts, hiding, name tags, edited chat, announcements and signs, running
//! commands, a permission provider and failure reasons of 1.4.
use bamboo_wasm::{
    Event, EventData, Manifest, NameTag, PermissionSubject, Plugin, Registrar, Shared, Status, abi,
    api, kind, priority,
};

/// 准许改时间的人。 / Who may change the time.
const GRANTED: Shared<Vec<String>> = Shared::new("granted");
/// 最近一次排命令的人。 / Who last queued a command.
const ASKED: Shared<String> = Shared::new("asked");
/// 命令和任务的编号。 / Command and task numbers.
const WARDEN: u64 = 0;
const LIST: u64 = 1;
const RAN: u64 = 5;

struct Warden;

impl Plugin for Warden {
    const MANIFEST: Manifest = Manifest::new("warden", "1.0.0").pooled();

    fn load(_: &str, r: &Registrar) -> Result<Self, Status> {
        r.command("warden", 0, WARDEN)?;
        r.command("list", 0, LIST)?;
        r.override_command("list")?;
        for kind in [
            kind::PRE_LOGIN,
            kind::LOGIN_VERDICT,
            kind::PLAYER_CHAT,
            kind::ANNOUNCEMENT,
            kind::SIGN_EDIT,
            kind::CUSTOM_CLICK,
        ] {
            r.event(kind, priority::NORMAL, false, 0)?;
        }
        r.permission_node("warden.here", 0)?;
        r.permission_provider(0)?;
        assert_eq!(api::set_hidden(1, 0), Err(Status::NO_CONTEXT));
        assert!(api::last_error()?.contains("`load` can only register"));
        // 原生宿主拒绝登记时原因进日志，更早的那句说的不是它。
        // When the native host refuses a registration the log has the reason; the one above is not it.
        // 后来的实例重放 `load`，登记都直接成功。 / Later instances replay `load`, where all succeed.
        if r.override_command("nowhere").is_err() {
            assert_eq!(api::last_error(), Err(Status::NOT_FOUND));
        }
        Ok(Self)
    }

    fn on_permission_query(
        &mut self,
        who: &PermissionSubject,
        node: &str,
        _: u64,
    ) -> Result<Option<bool>, Status> {
        Ok(match node {
            "minecraft.command.time" => {
                let granted = GRANTED.get()?.unwrap_or_default();
                Some(granted.contains(&who.name))
            }
            "warden.here" => Some(who.dimension == 0),
            _ => None,
        })
    }

    fn on_event(&mut self, event: &mut Event, _: u64) -> Result<(), Status> {
        let red = r#"{"text":"Go away","color":"red"}"#;
        match &event.data {
            EventData::PreLogin(login) => match login.name.as_str() {
                "Griefer" => event.deny_login_json(red),
                "Broken" => Err(Status::REFUSED),
                _ => Ok(()),
            },
            EventData::LoginVerdict(login) => {
                match (login.name.as_str(), login.verdict) {
                    ("Mallory", abi::VERDICT_ALLOWED) => event.deny_login("Not today")?,
                    ("Trudy", abi::VERDICT_ALLOWED) => event.deny_login_json(red)?,
                    ("Vip", abi::VERDICT_BANNED) => {
                        assert!(event.cancelled() && login.reason.contains("banned"));
                        event.set_cancelled(false);
                    }
                    // 查到一半出错，放行也不算。 / Failing halfway, letting them in does not count.
                    ("Shaky" | "Rogue", _) => {
                        event.set_cancelled(false);
                        return Err(Status::REFUSED);
                    }
                    _ => {}
                }
                Ok(())
            }
            EventData::PlayerChat(chat) => {
                assert_eq!(
                    api::set_event_text(r#""x""#),
                    Err(Status::UNAVAILABLE),
                    "a chat is no announcement"
                );
                match chat.text.as_str() {
                    "psst" => api::chat_recipients(&[]),
                    "shout" => api::chat_content(r#"{"text":"SHOUT"}"#),
                    // 出错的监听器改的不算。 / Edits of a failing listener are dropped.
                    "oops" => {
                        api::chat_content(r#""dropped""#)?;
                        Err(Status::REFUSED)
                    }
                    _ => Ok(()),
                }
            }
            EventData::Announcement(said) if said.kind == abi::ANNOUNCE_JOIN => {
                if said.text.contains("Muted") {
                    event.set_cancelled(true);
                } else if said.text.contains("Star") {
                    api::set_event_text(r#"{"text":"a star arrives"}"#)?;
                }
                Ok(())
            }
            EventData::SignEdit(_) => {
                api::set_event_sign_lines([r#""for""#, r#""sale""#, r#""""#, r#"{"text":"$5"}"#])
            }
            EventData::CustomClick(click) => api::message(
                click.player,
                &format!("picked {} {}", click.id, !click.payload.is_empty()),
            ),
            _ => Ok(()),
        }
    }

    fn on_task(&mut self, result: u64, user: u64) -> Result<(), Status> {
        assert_eq!(user, RAN);
        let who = api::find_player(&ASKED.get()?.ok_or(Status::NOT_FOUND)?)?;
        api::message(who.player, &format!("ran {result}"))
    }

    fn on_command(&mut self, sender: u64, args: &str, user: u64) -> Result<(), Status> {
        if user == LIST {
            return api::reply("our own list");
        }
        let (op, rest) = args.split_once(' ').unwrap_or((args, ""));
        match op {
            "who" => {
                let who = api::sender_info()?;
                return api::reply(&format!(
                    "kind {} player {} level {}",
                    who.kind,
                    who.player != 0 && who.player == sender,
                    who.level
                ));
            }
            "hide" => api::set_hidden(sender, rest.parse().map_err(|_| Status::INVALID)?)?,
            "sees" => api::set_sees_hidden(sender, rest == "1")?,
            "tag" => {
                let prefix = Some(r#"{"text":"[Mod] "}"#);
                let tag = NameTag {
                    prefix,
                    color: Some(6),
                    ..Default::default()
                };
                api::set_name_tag(sender, Some(tag))?;
                api::set_tab_order(sender, 7)?;
            }
            "untag" => api::set_name_tag(sender, None)?,
            // `run 等级 命令`，以控制台的身份；`as` 以自己的身份。
            // `run LEVEL COMMAND` as the console, `as` as the sender.
            "run" | "as" => {
                let (level, line) = rest.split_once(' ').ok_or(Status::INVALID)?;
                let level = level.parse().map_err(|_| Status::INVALID)?;
                ASKED.set(&api::player_name(sender)?)?;
                let who = (op == "as").then_some(sender);
                api::run_command(who, level, line, Some(RAN))?;
            }
            "quietly" => return api::run_command(None, 4, rest, None),
            "nodes" => {
                let mut found = String::new();
                for index in 0.. {
                    match api::permission_node_at(index) {
                        Ok((node, level)) if node == "minecraft.command.time" => {
                            found = format!("{node} {level}");
                        }
                        Ok(_) => {}
                        Err(Status::NOT_FOUND) => break,
                        Err(status) => return Err(status),
                    }
                }
                let here = api::has_permission(sender, "warden.here")?;
                return api::reply(&format!("{found} {here}"));
            }
            "grant" | "revoke" => {
                let name = api::player_name(sender)?;
                GRANTED.update(|names| {
                    names.retain(|known| *known != name);
                    if op == "grant" {
                        names.push(name.clone());
                    }
                })?;
                api::refresh_commands(Some(sender))?;
            }
            "ask" => {
                let id = "wasm.warden:pick";
                let dialog = format!(
                    r#"{{"type":"minecraft:notice","title":"Pick","action":{{"label":"This",
                    "action":{{"type":"minecraft:custom","id":"{id}","payload":{{"n":1}}}}}}}}"#
                );
                api::show_dialog(sender, &dialog)?;
            }
            "why" => {
                assert_eq!(api::last_error(), Err(Status::NOT_FOUND));
                assert_eq!(api::reply_json("{oops"), Err(Status::INVALID));
                let native = api::last_error()?;
                // 成功的调用不盖住它，问几次都在。 / Calls that work do not hide it, nor does asking.
                api::game_tick()?;
                assert_eq!(api::last_error()?, native);
                let me = api::player(sender)?;
                let dim = me.dimension;
                let area = bamboo_wasm::Area {
                    dimension: dim,
                    max: bamboo_wasm::BlockPos { x: 1, y: 1, z: 1 },
                    ..Default::default()
                };
                while api::players_in(area) != Err(Status::REFUSED) {}
                let own = api::last_error()?;
                // 后来原生宿主又拒绝了一次。 / Then the native host refuses again.
                assert_eq!(api::set_hidden(sender, 1 << 20), Err(Status::INVALID));
                let later = api::last_error()?;
                return api::reply(&format!("{native} | {own} | {later}"));
            }
            _ => return Err(Status::INVALID),
        }
        api::reply("done")
    }
}

bamboo_wasm::export!(Warden);
