//! 把验过的消息按接收者分别装进 `player_chat`。
//!
//! Pack a verified message into `player_chat`, once per recipient.

use mc_bamboo_protocol::{
    packet::play::{
        ChatVisibility, DisguisedChat, InlineChatType, InlinePlayerChat, PlayerChat, SystemChat,
    },
    text::Component,
};

use crate::{inbound::PlayerId, links::Links, plugin::hiding::Listing, region::Region};
use std::sync::Arc;

use super::chain::{MAX_TRACKED, SignedMessage};

const TOO_MANY: &str = "multiplayer.disconnect.too_many_pending_chats";

/// 只有这些人收得到。 / Only these players receive it.
pub(crate) type Recipients = Arc<std::collections::BTreeSet<PlayerId>>;

/// 显示成什么、给谁看，缺省是原文、所有人。 / What is shown and to whom; by default the text to everyone.
#[derive(Clone, Default)]
pub(crate) struct Shown {
    /// 协议的 `unsigned_content`，签名照旧签的是原文。
    /// The protocol's `unsigned_content`; the signature still covers the original text.
    pub unsigned: Option<Component>,
    pub only: Option<Recipients>,
}

pub(crate) trait Binding: Clone + Send + Sync + 'static {
    fn send(&self, links: &mut Links, to: PlayerId, packet: PlayerChat<'_>);
    /// 同一句话，不说是谁签的：客户端名单上没有说话的人时，签名聊天会让它断开。
    /// The same line without its signer: a signed message from someone missing in the client's
    /// player list makes the client disconnect.
    fn disguise(&self, links: &mut Links, to: PlayerId, packet: DisguisedChat<'_>);
}

impl Binding for i32 {
    fn send(&self, links: &mut Links, to: PlayerId, mut packet: PlayerChat<'_>) {
        packet.chat_type = *self;
        links.send(to, &packet);
    }

    fn disguise(&self, links: &mut Links, to: PlayerId, mut packet: DisguisedChat<'_>) {
        packet.chat_type = *self;
        links.send(to, &packet);
    }
}

impl Binding for Arc<InlineChatType> {
    fn send(&self, links: &mut Links, to: PlayerId, packet: PlayerChat<'_>) {
        links.send(
            to,
            &InlinePlayerChat {
                packet,
                decoration: self,
            },
        );
    }

    fn disguise(&self, links: &mut Links, to: PlayerId, packet: DisguisedChat<'_>) {
        use mc_bamboo_data::world_registries::ChatParameter;
        use mc_bamboo_nbt::Tag;
        let empty = Component::text("");
        let part = |parameter: &ChatParameter| match parameter {
            ChatParameter::Sender => packet.name,
            ChatParameter::Target => packet.target_name.unwrap_or(&empty),
            ChatParameter::Content => packet.message,
        };
        let parts = self.chat.parameters.iter().map(part);
        let parts = parts.map(|part| part.tag().clone()).collect();
        let mut line = vec![
            (
                "translate".to_owned(),
                Tag::String(self.chat.translation_key.clone()),
            ),
            ("with".to_owned(), Tag::List(parts)),
        ];
        if let Tag::Compound(style) = &self.chat.style {
            line.extend(style.iter().cloned());
        }
        let content = Component::trusted(Tag::Compound(line));
        links.send(
            to,
            &SystemChat {
                content: &content,
                overlay: false,
            },
        );
    }
}

/// 发给聊天设成“全部”、链路还开着、也没被插件排除的玩家，包括发送者自己。
/// 官方断开时立刻把玩家移出名单，Bamboo 要等 `Leave`，所以这里还要查 `is_open`。
///
/// Sends to every player whose chat visibility is full, whose link is still open and whom no
/// plugin left out, including the sender. Official servers remove a player from the list as soon
/// as it disconnects; Bamboo waits for `Leave`, so `is_open` is checked here too.
pub(crate) fn broadcast<T: Binding>(
    region: &mut Region,
    message: &SignedMessage,
    chat_type: T,
    name: &Component,
    target_name: Option<&Component>,
    shown: Shown,
) {
    let links = &region.links;
    let ids: Vec<PlayerId> = region
        .players
        .iter()
        .filter(|(id, player)| {
            player.client.chat_visibility == ChatVisibility::Full
                && links.is_open(**id)
                && shown.only.as_ref().is_none_or(|only| only.contains(id))
        })
        .map(|(id, _)| *id)
        .collect();
    let unsigned = shown.unsigned.as_ref();
    for id in ids {
        send_one(region, id, message, &chat_type, name, target_name, unsigned);
    }
    // 不在主控手里的岛上的接收者：消息按主控接受它们的先后进那个岛的出站队列，岛落地时
    // 照样逐个接收者打包，每名接收者的索引、签名缓存和待确认名单只由他自己的岛在投递时改
    // （计划 5.5.3）。
    // Receivers on islands that are away: the message joins that island's
    // outbound queue in the order the master accepted it and is packed per
    // receiver when the island lands; each receiver's index, signature cache
    // and pending list change only on their own island at delivery (plan 5.5.3).
    region.links.fan_out(|| {
        let message = message.clone();
        let name = name.clone();
        let target_name = target_name.cloned();
        std::sync::Arc::new(move |region: &mut Region| {
            broadcast(
                region,
                &message,
                chat_type.clone(),
                &name,
                target_name.as_ref(),
                shown.clone(),
            );
        })
    });
}

/// 只发给一个人。对方把聊天关成“仅系统”或“隐藏”、或者链路已关时都不发。
///
/// Sends to one player. Skipped when their chat is system-only or hidden, or their link is closed.
pub(crate) fn send_signed_to(
    region: &mut Region,
    to: PlayerId,
    message: &SignedMessage,
    chat_type: i32,
    name: &Component,
    target_name: Option<&Component>,
    unsigned: Option<&Component>,
) {
    let visible = region.links.is_open(to)
        && region
            .players
            .get(&to)
            .is_some_and(|player| player.client.chat_visibility == ChatVisibility::Full);
    if visible {
        send_one(region, to, message, &chat_type, name, target_name, unsigned);
    }
}

fn send_one<T: Binding>(
    region: &mut Region,
    to: PlayerId,
    message: &SignedMessage,
    chat_type: &T,
    name: &Component,
    target_name: Option<&Component>,
    unsigned: Option<&Component>,
) {
    // 名单上没有他的人只看到一句没有签名的话。 / Those who cannot see him listed get an unsigned line.
    if let Some(hiding) = &region.global.hiding
        && let Some(viewer) = region.players.get(&to)
        && hiding.listing(&message.sender, &viewer.uuid) == Listing::Unknown
    {
        let content = Component::text(message.content.clone());
        chat_type.disguise(
            &mut region.links,
            to,
            DisguisedChat {
                message: unsigned.unwrap_or(&content),
                chat_type: 0,
                name,
                target_name,
            },
        );
        return;
    }
    let (global_index, packed) = {
        let Some(player) = region.players.get_mut(&to) else {
            return;
        };
        let global_index = player.chat.next_index;
        player.chat.next_index = global_index.wrapping_add(1);
        let packed = player.chat.cache.pack(&message.last_seen);
        (global_index, packed)
    };
    chat_type.send(
        &mut region.links,
        to,
        PlayerChat {
            global_index,
            sender: message.sender,
            index: message.index,
            signature: message.signature.as_ref(),
            content: &message.content,
            time_millis: message.time_millis,
            salt: message.salt,
            last_seen: &packed,
            unsigned_content: unsigned,
            chat_type: 0,
            name,
            target_name,
        },
    );
    // 没有签名时官方只增加 `nextChatIndex`，不推进已读窗口。
    //
    // Without a signature, official code only increments `nextChatIndex`. It does not
    // advance the seen window.
    let Some(signature) = message.signature else {
        return;
    };
    let Some(player) = region.players.get_mut(&to) else {
        return;
    };
    player.chat.cache.push(&message.last_seen, Some(signature));
    player.chat.seen.add_pending(signature);
    let too_many = player.chat.seen.len() > MAX_TRACKED;
    if too_many {
        region.links.kick(to, &Component::translate(TOO_MANY, []));
    }
}
