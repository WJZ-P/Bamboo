//! 聊天监听器对单条消息的替换与装饰。 / Replacement and decoration of a single chat message.

use super::{abi, context::text_component, handle, header, scoped_with_chat};
use crate::{inbound::PlayerId, region::Region};
use mc_bamboo_data::world_registries::{self, CORE_CHAT_DECORATIONS, ChatParameter};
use mc_bamboo_plugin::abi::Status;
use mc_bamboo_protocol::text::Component;

pub(crate) struct Decoration {
    pub chat_type: i32,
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
        if !parameters.contains(&ChatParameter::Content)
            || parameters.contains(&ChatParameter::Target) && target.is_empty()
        {
            return Status::INVALID;
        }
        let component = |s: &str| (!s.is_empty()).then(|| text_component(s, true)).transpose();
        let (Ok(sender), Ok(target)) = (component(sender), component(target)) else {
            return Status::INVALID;
        };
        let Ok(chat_type) = i32::try_from(id) else {
            return Status::INVALID;
        };
        self.pending = Some(Edit::Decorate(Decoration {
            chat_type,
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

pub(crate) enum Outcome {
    Original,
    Cancelled,
    Replace(Component),
    Decorate(Decoration),
}

#[cold]
#[inline(never)]
pub(crate) fn event(region: &mut Region, player: PlayerId, text: &str) -> Outcome {
    let mut changes = Changes::default();
    let mut event = abi::PlayerChat {
        header: header::<abi::PlayerChat>(),
        player: handle(player),
        text: abi::Str::borrowed(text),
    };
    scoped_with_chat(region, Some(&mut changes), |session, ctx, lease| unsafe {
        session.hooks.dispatch_chat(&mut event, ctx, lease)
    });
    if event.header.flags & abi::CANCELLED != 0 {
        return changes
            .replacement
            .map_or(Outcome::Cancelled, Outcome::Replace);
    }
    changes
        .decoration
        .map_or(Outcome::Original, Outcome::Decorate)
}
