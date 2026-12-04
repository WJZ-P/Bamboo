//! 命令单测共用的小场景：几名玩家各带一个假链路，跑一条命令后把收到的系统消息解成
//! 「翻译键(参数, ...)」的短文本，并取出命令的返回值。
//!
//! A small shared scene for command unit tests: a few players with fake links; after one
//! command the received system messages are decoded into short `key(arg, ...)` strings and
//! the command's return value is taken.

use std::sync::{Arc, Mutex};

use mc_bamboo_core::Vec3;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    codec::Reader,
    frame::{MAX_FRAME_LEN, find_frame},
    packet::{
        ClientboundPacket,
        play::{ClientInformation, GameMode, SystemChat},
    },
};
use mc_bamboo_world::flat;
use uuid::Uuid;

use crate::{
    command::feedback,
    global::Global,
    inbound::{PlayerId, PlayerSink},
    outgoing::Outgoing,
    player::Player,
    region::Region,
};

#[derive(Default, Clone)]
pub(crate) struct Sink(pub(crate) Arc<Mutex<Vec<u8>>>);

impl PlayerSink for Sink {
    fn send(&mut self, frames: Outgoing) -> bool {
        self.0
            .lock()
            .expect("测试输出锁不该中毒")
            .extend(frames.to_raw_bytes());
        true
    }

    fn close(&mut self) {}
}

impl Sink {
    /// 取走攒下的全部帧（包 ID, 负载）。
    ///
    /// Take every collected frame as (packet id, body).
    pub(crate) fn take_frames(&self) -> Vec<(i32, Vec<u8>)> {
        let bytes = std::mem::take(&mut *self.0.lock().expect("测试输出锁不该中毒"));
        let mut out = Vec::new();
        let mut rest = bytes.as_slice();
        while let Some(bounds) = find_frame(rest, MAX_FRAME_LEN).expect("测试帧合法") {
            let end = bounds.header_len + bounds.payload_len;
            let payload = &rest[bounds.header_len..end];
            rest = &rest[end..];
            let mut reader = Reader::new(payload);
            let id = reader.varint().expect("帧有包 ID");
            out.push((id, reader.remaining().to_vec()));
        }
        out
    }
}

/// 一组玩家和他们的链路。
///
/// A group of players and their links.
pub(crate) struct Scene {
    pub(crate) global: Global,
    pub(crate) region: Region,
    pub(crate) players: Vec<(PlayerId, Sink)>,
    /// 上一条命令之后每名玩家收到的帧（包 ID, 负载）。
    ///
    /// The frames (packet id, body) each player received from the last command.
    pub(crate) received: Vec<Vec<(i32, Vec<u8>)>>,
}

impl Scene {
    /// `names` 里每项是（名字, 权限等级）；第一名玩家站在超平坦地面 (8.5, 8.5)，后面的依次往 +x
    /// 挪 2 格。
    ///
    /// Each entry of `names` is (name, permission level); the first player stands on the
    /// flat surface at (8.5, 8.5), each next one 2 blocks further along +x.
    pub(crate) fn new(names: &[(&str, u8)]) -> Self {
        let mut region = Region::new(2, 20, false);
        region.global.send_command_feedback = true;
        let mut players = Vec::new();
        for (index, (name, level)) in names.iter().enumerate() {
            let id = PlayerId(index as i32 + 1);
            let mut player = Player::new(
                id,
                Uuid::from_u128(id.0 as u128),
                (*name).to_owned(),
                GameMode::Creative,
                ClientInformation::default(),
                Vec3::new(
                    8.5 + 2.0 * index as f64,
                    f64::from(flat::surface_y() + 1),
                    8.5,
                ),
            );
            player.permission_level = *level;
            player.is_op = *level > 0;
            region.insert_player(player);
            let sink = Sink::default();
            region.links.add(id, Box::new(sink.clone()));
            players.push((id, sink));
        }
        let received = vec![Vec::new(); players.len()];
        Self {
            global: Global::default(),
            region,
            players,
            received,
        }
    }

    pub(crate) fn id(&self, index: usize) -> PlayerId {
        self.players[index].0
    }

    /// 以第 `index` 名玩家跑一条命令，返回（这名玩家收到的系统消息, 命令的返回值）。每名玩家
    /// 收到的全部帧留在 [`Scene::received`] 里。
    ///
    /// Run one command as player `index`; returns (the system messages that player
    /// received, the command's return value). Every player's frames stay in
    /// [`Scene::received`].
    pub(crate) fn run_as(&mut self, index: usize, command: &str) -> (Vec<String>, Option<i32>) {
        let id = self.id(index);
        feedback::take_result();
        for (_, sink) in &self.players {
            sink.take_frames();
        }
        #[cfg(not(test))]
        crate::command::on_command_public(&mut self.global, &mut self.region, id, command);
        #[cfg(test)]
        crate::command::on_command(&mut self.global, &mut self.region, id, command, None);
        let result = feedback::take_result();
        self.region.links.flush();
        self.received = self
            .players
            .iter()
            .map(|(_, sink)| sink.take_frames())
            .collect();
        (self.messages(index), result)
    }

    /// 第一名玩家跑一条命令。
    ///
    /// Run one command as the first player.
    pub(crate) fn run(&mut self, command: &str) -> (Vec<String>, Option<i32>) {
        self.run_as(0, command)
    }

    /// 上一条命令之后第 `index` 名玩家收到的系统消息。
    ///
    /// The system messages player `index` received from the last command.
    pub(crate) fn messages(&self, index: usize) -> Vec<String> {
        self.packets(index, SystemChat::ID)
            .filter_map(|body| {
                let mut nbt =
                    mc_bamboo_nbt::Reader::new(body, mc_bamboo_nbt::Accounter::unlimited());
                let tag = nbt.tag().ok()?;
                Some(describe(&tag))
            })
            .collect()
    }

    /// 上一条命令之后第 `index` 名玩家收到的某种包的负载。
    ///
    /// The bodies of one packet kind player `index` received from the last command.
    pub(crate) fn packets(&self, index: usize, packet: i32) -> impl Iterator<Item = &[u8]> {
        self.received[index]
            .iter()
            .filter(move |(id, _)| *id == packet)
            .map(|(_, body)| body.as_slice())
    }

    /// 上一条命令之后第 `index` 名玩家收到的 `disguised_chat`：（消息, 聊天类型, 名字, 目标名）。
    ///
    /// The `disguised_chat` packets player `index` received from the last command:
    /// (message, chat type, name, target name).
    #[cfg(test)]
    pub(crate) fn disguised_chats(
        &self,
        index: usize,
    ) -> Vec<(String, i32, String, Option<String>)> {
        use mc_bamboo_protocol::packet::play::DisguisedChat;
        self.packets(index, <DisguisedChat<'_> as ClientboundPacket>::ID)
            .filter_map(|body| {
                let mut nbt =
                    mc_bamboo_nbt::Reader::new(body, mc_bamboo_nbt::Accounter::unlimited());
                let message = describe(&nbt.tag().ok()?);
                let mut reader = Reader::new(&body[nbt.read()..]);
                let chat_type = reader.varint().ok()? - 1;
                let rest = reader.remaining();
                let mut nbt =
                    mc_bamboo_nbt::Reader::new(rest, mc_bamboo_nbt::Accounter::unlimited());
                let name = describe(&nbt.tag().ok()?);
                let rest = &rest[nbt.read()..];
                let target = match rest.first() {
                    Some(1) => {
                        let mut nbt = mc_bamboo_nbt::Reader::new(
                            &rest[1..],
                            mc_bamboo_nbt::Accounter::unlimited(),
                        );
                        Some(describe(&nbt.tag().ok()?))
                    }
                    _ => None,
                };
                Some((message, chat_type, name, target))
            })
            .collect()
    }
}

/// 把一个文本组件写成短文本：翻译键带括号参数，字面文本原样，`extra` 依次跟在后面，
/// 红色失败消息外面那层空组件省掉。
///
/// Render a text component as a short string: a translation key with its arguments in
/// parentheses, literal text as is, `extra` children appended; the empty red wrapper of a
/// failure message disappears.
pub(crate) fn describe(tag: &Tag) -> String {
    match tag {
        Tag::String(text) => text.clone(),
        Tag::Compound(entries) => {
            let field = |name: &str| entries.iter().find(|(key, _)| key == name).map(|(_, v)| v);
            let mut out = String::new();
            if let Some(Tag::String(key)) = field("translate") {
                out.push_str(key);
                if let Some(Tag::List(args)) = field("with") {
                    let args: Vec<String> = args.iter().map(describe).collect();
                    out.push('(');
                    out.push_str(&args.join(", "));
                    out.push(')');
                }
            } else if let Some(Tag::String(text)) = field("text") {
                out.push_str(text);
            } else if let Some(Tag::String(text)) = field("") {
                out.push_str(text);
            }
            if let Some(Tag::List(extra)) = field("extra") {
                for child in extra {
                    out.push_str(&describe(child));
                }
            }
            out
        }
        Tag::List(items) => items.iter().map(describe).collect(),
        Tag::Int(value) => value.to_string(),
        Tag::Byte(value) => value.to_string(),
        Tag::Short(value) => value.to_string(),
        Tag::Long(value) => value.to_string(),
        Tag::Float(value) => value.to_string(),
        Tag::Double(value) => value.to_string(),
        other => format!("{other:?}"),
    }
}
