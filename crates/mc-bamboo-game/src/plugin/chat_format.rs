//! 聊天监听器对单条消息的替换与装饰。 / Replacement and decoration of a single chat message.

use super::{Draft, abi, context::text_component, handle, header, scoped_with_chat};
use crate::{inbound::PlayerId, region::Region};
use mc_bamboo_data::world_registries::{self, CORE_CHAT_DECORATIONS, ChatParameter};
use mc_bamboo_plugin::{abi::Status, fail};
use mc_bamboo_protocol::{
    packet::play::{InlineChatDecoration, InlineChatType},
    text::Component,
};
use std::sync::Arc;

pub(crate) enum Binding {
    Registry(i32),
    Inline(Arc<InlineChatType>),
}

pub(crate) struct Decoration {
    pub binding: Binding,
    pub sender: Option<Component>,
    pub target: Option<Component>,
}

enum Edit {
    Replace(Component),
    Decorate(Decoration),
}

#[derive(Default)]
pub(super) struct Changes {
    pending: Option<Edit>,
    replacement: Option<Component>,
    decoration: Option<Decoration>,
}

impl Changes {
    pub(super) fn replace(&mut self, content: Component) -> Status {
        self.pending = Some(Edit::Replace(content));
        Status::OK
    }

    pub(super) fn decorate(&mut self, key: &str, sender: &str, target: &str) -> Status {
        let Some(id) = world_registries::id_of("minecraft:chat_type", key) else {
            return Status::NOT_FOUND;
        };
        let registries = world_registries::active();
        let parameters = match registries
            .as_deref()
            .and_then(|world| world.chat_types.as_ref())
        {
            Some(table) => table
                .decorations
                .get(id)
                .map(|entry| entry.parameters.as_slice()),
            None => CORE_CHAT_DECORATIONS.get(id).map(|entry| entry.parameters),
        };
        let Some(parameters) = parameters else {
            return Status::NOT_FOUND;
        };
        if !valid_parameters(parameters, target) {
            return fail!(INVALID, "this chat type shows a target, but none was given");
        }
        let Ok(chat_type) = i32::try_from(id) else {
            return Status::INVALID;
        };
        self.set_decoration(Binding::Registry(chat_type), sender, target)
    }

    pub(super) fn decorate_inline(&mut self, source: &str, sender: &str, target: &str) -> Status {
        let raw: serde_json::Value = match serde_json::from_str(source) {
            Ok(raw) => raw,
            Err(e) => return fail!(INVALID, "bad chat type JSON: {e}"),
        };
        let Some(chat) = decode_decoration(&raw["chat"], target) else {
            return fail!(
                INVALID,
                "chat needs translation_key and parameters with content, and target when it is used"
            );
        };
        let Some(narration) = decode_decoration(&raw["narration"], target) else {
            return fail!(
                INVALID,
                "narration needs translation_key and parameters with content, and target when it is used"
            );
        };
        let binding = Binding::Inline(Arc::new(InlineChatType { chat, narration }));
        self.set_decoration(binding, sender, target)
    }

    fn set_decoration(&mut self, binding: Binding, sender: &str, target: &str) -> Status {
        let component = |s: &str| (!s.is_empty()).then(|| text_component(s, true)).transpose();
        let (sender, target) = match (component(sender), component(target)) {
            (Ok(sender), Ok(target)) => (sender, target),
            (Err(status), _) | (_, Err(status)) => return status,
        };
        self.pending = Some(Edit::Decorate(Decoration {
            binding,
            sender,
            target,
        }));
        Status::OK
    }

    pub(super) fn finish_listener(&mut self, accept: bool, flags: &mut u16) {
        let pending = self.pending.take();
        if !accept {
            return;
        }
        if *flags & abi::CANCELLED == 0 {
            self.replacement = None;
        }
        match pending {
            Some(Edit::Replace(content)) => {
                *flags |= abi::CANCELLED;
                self.replacement = Some(content);
            }
            Some(Edit::Decorate(decoration)) => self.decoration = Some(decoration),
            None => {}
        }
    }
}

fn valid_parameters(parameters: &[ChatParameter], target: &str) -> bool {
    parameters.contains(&ChatParameter::Content)
        && (!parameters.contains(&ChatParameter::Target) || !target.is_empty())
}

fn decode_decoration(raw: &serde_json::Value, target: &str) -> Option<InlineChatDecoration> {
    let translation_key = raw.get("translation_key")?.as_str()?;
    let parameters: Vec<_> = raw
        .get("parameters")?
        .as_array()?
        .iter()
        .map(|p| ChatParameter::parse(p.as_str()?))
        .collect::<Option<_>>()?;
    if translation_key.is_empty()
        || translation_key.encode_utf16().count() > 32_767
        || !valid_parameters(&parameters, target)
    {
        return None;
    }
    let style = if let Some(style) = raw.get("style") {
        mc_bamboo_protocol::components::text::checked_style(&mc_bamboo_nbt::json::json_to_tag(
            style,
        ))?
    } else {
        mc_bamboo_nbt::Tag::Compound(Vec::new())
    };
    Some(InlineChatDecoration {
        translation_key: translation_key.to_owned(),
        parameters,
        style,
    })
}

pub(crate) enum Outcome {
    Original,
    Cancelled,
    Replace(Component),
    Decorate(Decoration),
}

/// 监听器的决定，连同给谁看、显示成什么。 / The listeners' decision, who receives it and what is shown.
#[cold]
#[inline(never)]
pub(crate) fn event(region: &mut Region, player: PlayerId, text: &str) -> (Outcome, Draft) {
    let mut changes = Changes::default();
    let mut event = abi::PlayerChat {
        header: header::<abi::PlayerChat>(),
        player: handle(player),
        text: abi::Str::borrowed(text),
    };
    let draft = scoped_with_chat(region, Some(&mut changes), |session, ctx, lease| {
        ctx.editing(abi::PLAYER_CHAT, |ctx| unsafe {
            session.hooks.dispatch_chat(&mut event, ctx, lease);
        })
    });
    let outcome = if event.header.flags & abi::CANCELLED != 0 {
        changes
            .replacement
            .map_or(Outcome::Cancelled, Outcome::Replace)
    } else {
        changes
            .decoration
            .map_or(Outcome::Original, Outcome::Decorate)
    };
    let mut draft = draft.unwrap_or_default();
    // 说话的人总收得到。 / The speaker always receives it.
    if let Some(recipients) = &mut draft.recipients {
        recipients.insert(player);
    }
    (outcome, draft)
}
