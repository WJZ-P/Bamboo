//! 全局权限查询使用在线名单快照。 / Server-wide permission queries use an online roster snapshot.

use super::{Session, abi, handle};
use crate::{global::RosterEntry, inbound::PlayerId};
use std::{collections::BTreeMap, sync::Arc};
use uuid::Uuid;

pub(crate) type Players = BTreeMap<PlayerId, Profile>;

#[derive(Clone)]
pub(crate) struct Profile {
    name: String,
    uuid: Uuid,
    level: u8,
}

impl From<&RosterEntry> for Profile {
    fn from(entry: &RosterEntry) -> Self {
        Self {
            name: entry.name.clone(),
            uuid: entry.uuid,
            level: entry.permission_level,
        }
    }
}

#[derive(Clone)]
pub(crate) struct View {
    pub session: Arc<Session>,
    pub players: Arc<Players>,
}

impl View {
    pub(super) fn allows(&self, id: PlayerId, key: &str) -> Option<bool> {
        let profile = self.players.get(&id)?;
        Some(allows(
            &self.session.hooks,
            id,
            profile.uuid,
            &profile.name,
            profile.level,
            key,
        ))
    }
}

pub(crate) fn allows(
    hooks: &mc_bamboo_plugin::HookTable,
    id: PlayerId,
    uuid: Uuid,
    name: &str,
    level: u8,
    node: &str,
) -> bool {
    let (high, low) = uuid.as_u64_pair();
    hooks.allows(handle(id), abi::Uuid { high, low }, name, level, node)
}
