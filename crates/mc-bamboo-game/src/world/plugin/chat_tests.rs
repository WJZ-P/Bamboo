use super::super::tests::{Harness, body_of, client_requesting};
use super::*;
use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_data::{
    packets::play::clientbound,
    registries::chat_type::{CHAT, TEAM_MSG_COMMAND_INCOMING},
};
use mc_bamboo_protocol::{
    packet::play::{ChatVisibility, LastSeenUpdate, PlayerChat, RemoteChatSession, SystemChat},
    text::Component,
};
use std::sync::Mutex;

static OBSERVED: Mutex<Vec<(u64, bool)>> = Mutex::new(Vec::new());

struct Format(Api);
impl Plugin for Format {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::PLAYER_CHAT, abi::LOW, false, 0)?;
        reg.event(abi::PLAYER_CHAT, abi::HIGH, false, 1)?;
        reg.monitor(abi::PLAYER_CHAT, false, 2)?;
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        assert_eq!(self.0.replace_chat("outside"), Err(Status::UNAVAILABLE));
        assert_eq!(
            self.0.decorate_chat("minecraft:chat", None, None),
            Err(Status::UNAVAILABLE)
        );
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, e: &mut Event<'_>, stage: u64) -> Result<(), Status> {
        let EventData::Chat(text) = e.data else {
            return Err(Status::INVALID);
        };
        match (stage, text) {
            (0, "replace-json") => self
                .0
                .replace_chat_json(r#"{"text":"formatted","color":"red"}"#),
            (0, "replace-plain" | "restore") => self.0.replace_chat("replacement"),
            (0, "discard") => {
                self.0.replace_chat("discarded replacement")?;
                Err(Status::REFUSED)
            }
            (0, "decorate") => {
                assert_eq!(
                    self.0.decorate_chat("bamboo:unknown", None, None),
                    Err(Status::NOT_FOUND)
                );
                assert_eq!(
                    self.0
                        .decorate_chat("minecraft:team_msg_command_incoming", None, None),
                    Err(Status::INVALID)
                );
                self.0.decorate_chat(
                    "minecraft:team_msg_command_incoming",
                    Some(r#""Display""#),
                    Some(r#""Team""#),
                )
            }
            (0, "inline") => {
                assert_eq!(self.0.decorate_chat_inline(
                    r#"{"chat":{"translation_key":"x","parameters":["sender"]},"narration":{"translation_key":"y","parameters":["content"]}}"#,
                    None, None,
                ), Err(Status::INVALID));
                self.0.decorate_chat_inline(
                    r#"{"chat":{"translation_key":"chat.type.text","parameters":["sender","content"],"style":{"color":"red"}},"narration":{"translation_key":"chat.type.text.narrate","parameters":["sender","content"]}}"#,
                    None, None,
                )
            }
            (1, "restore") => {
                assert!(e.cancelled());
                assert_eq!(e.set_cancelled(false), Status::OK);
                Ok(())
            }
            _ => Ok(()),
        }
    }
    fn on_monitor(&self, e: &Event<'_>, _: u64) -> Result<(), Status> {
        self.0.replace_chat("discarded monitor replacement")?;
        OBSERVED.lock().unwrap().push((e.player, e.cancelled()));
        Ok(())
    }
}
mod lockstep {
    use super::Format;
    bamboo_plugin::export_plugin!(Format, static_when = test);
}
mod mixed {
    use super::Format;
    bamboo_plugin::export_plugin!(Format, static_when = test);
}

#[test]
fn chat_format_keeps_signature_chain_and_connection_indices() {
    let dir = super::super::datapack_tests::WorldDir::new("plugin-chat-format");
    let (key, der) = crate::chat::service_key();
    for (threads, descriptor) in [
        (0, lockstep::bamboo_plugin_v1()),
        (2, mixed::bamboo_plugin_v1()),
    ] {
        OBSERVED.lock().unwrap().clear();
        let mut h = Harness::new_islands(2, threads);
        if let Some(session) = h.world.plugins.take() {
            session.hooks.disable();
            h.world.master.global.plugin_timers = Default::default();
        }
        let mut loader = mc_bamboo_plugin::Loader::default();
        unsafe {
            loader.register("format", dir.root(), descriptor).unwrap();
        }
        h.world.install_plugins(loader.freeze().unwrap(), false);
        assert!(h.region().service_keys.replace(std::slice::from_ref(&der)));
        let sender = h.join_and_settle("Sender");
        let receiver = h.join_and_settle("Receiver");
        h.move_to(&receiver, 408.5, 8.5);
        h.receive_all_chunks(&receiver);
        assert_ne!(
            h.world.islands.island_of_player(sender.id),
            h.world.islands.island_of_player(receiver.id)
        );
        let system_only = h.join_and_settle("System");
        h.request(
            &system_only,
            PlayRequest::ClientInformation(mc_bamboo_protocol::packet::play::ClientInformation {
                chat_visibility: ChatVisibility::System,
                ..client_requesting(2)
            }),
        );
        let session_id = uuid::Uuid::from_u128(50);
        let expires_at_millis = 4_102_444_800_000;
        h.request(
            &sender,
            PlayRequest::ChatSession(RemoteChatSession {
                session_id,
                expires_at_millis,
                public_key: der.clone(),
                key_signature: crate::chat::sign_profile(
                    &key,
                    sender.uuid,
                    expires_at_millis,
                    &der,
                ),
            }),
        );
        h.tick();
        for client in [&sender, &receiver, &system_only] {
            client.take_frames();
        }

        let decorated_name = Component::text("Display");
        let decorated_target = Component::text("Team");
        let normal_name = Component::text("Sender");
        let mut global_index = 0;
        for (index, text) in [
            "original",
            "replace-json",
            "decorate",
            "inline",
            "restore",
            "replace-plain",
            "discard",
        ]
        .into_iter()
        .enumerate()
        {
            let index = i32::try_from(index).unwrap();
            let salt = 54;
            let time_millis = 1_000 + i64::from(index) * 1_000;
            let signature = secure_chat::sign_chat_for_test(
                &key,
                sender.uuid,
                session_id,
                index,
                text,
                time_millis,
                salt,
            );
            h.request(
                &sender,
                PlayRequest::Chat {
                    message: text.into(),
                    signature: Some(signature.clone()),
                    time_millis,
                    salt,
                    last_seen: LastSeenUpdate::EMPTY,
                },
            );
            h.tick();
            let replaced = match text {
                "replace-json" => Some(Component::trusted(mc_bamboo_nbt::Tag::Compound(vec![
                    ("color".into(), mc_bamboo_nbt::Tag::String("red".into())),
                    (
                        "text".into(),
                        mc_bamboo_nbt::Tag::String("formatted".into()),
                    ),
                ]))),
                "replace-plain" => Some(Component::text("replacement")),
                _ => None,
            };
            let (want_id, want_body) = if let Some(content) = &replaced {
                (
                    clientbound::SYSTEM_CHAT,
                    body_of(crate::links::encode_frames(&SystemChat {
                        content,
                        overlay: false,
                    })),
                )
            } else {
                let (chat_type, name, target_name) = if text == "decorate" {
                    (
                        TEAM_MSG_COMMAND_INCOMING,
                        &decorated_name,
                        Some(&decorated_target),
                    )
                } else {
                    (CHAT, &normal_name, None)
                };
                let mut body = body_of(crate::links::encode_frames(&PlayerChat {
                    global_index,
                    sender: sender.uuid,
                    index,
                    signature: Some(&signature),
                    content: text,
                    time_millis,
                    salt,
                    last_seen: &[],
                    unsigned_content: None,
                    chat_type,
                    name,
                    target_name,
                }));
                if text == "inline" {
                    let mut name_wire = Vec::new();
                    normal_name.write(&mut name_wire);
                    let bound = body.len() - name_wire.len() - 2;
                    assert_eq!(body[bound], 1);
                    let expected = b"\x00\x0echat.type.text\x02\x00\x02\x0a\x08\x00\x05color\x00\x03red\x00\x16chat.type.text.narrate\x02\x00\x02\x0a\x00";
                    body.splice(bound..=bound, expected.iter().copied());
                }
                global_index += 1;
                (clientbound::PLAYER_CHAT, body)
            };
            for client in [&sender, &receiver, &system_only] {
                let frames = client.take_frames();
                let chat: Vec<_> = frames
                    .iter()
                    .filter(|f| matches!(f.id, clientbound::PLAYER_CHAT | clientbound::SYSTEM_CHAT))
                    .map(|f| (f.id, &f.body))
                    .collect();
                if client.id == system_only.id {
                    assert!(chat.is_empty(), "system-only audience on {text}");
                } else {
                    assert_eq!(chat, [(want_id, &want_body)], "{text}, driver {threads}");
                    let state = &h.player(client).chat;
                    assert_eq!(state.next_index, global_index);
                    assert_eq!(state.seen.len(), 20 + global_index as usize);
                }
            }
        }
        let sender = crate::plugin::handle(sender.id);
        assert_eq!(
            *OBSERVED.lock().unwrap(),
            // 最后一条的监听器出了错：它的替换不算，插件照常收到这一条。
            // The last listener failed: its replacement is dropped, the plugin still sees the line.
            [false, true, false, false, false, true, false].map(|cancelled| (sender, cancelled))
        );
    }
}
