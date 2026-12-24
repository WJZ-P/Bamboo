//! 全局权限查询使用在线名单快照。 / Server-wide permission queries use an online roster snapshot.

use super::{Session, abi, handle};
use crate::{command::rights, global::RosterEntry, inbound::PlayerId};
use mc_bamboo_core::DimId;
use mc_bamboo_plugin::HookTable;
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};
use uuid::Uuid;

pub(crate) type Players = BTreeMap<PlayerId, Profile>;

#[derive(Clone)]
pub(crate) struct Profile {
    name: String,
    uuid: Uuid,
    level: u8,
    /// 各份快照共用一格，玩家换维度时岛直接写。
    /// Shared by every snapshot; the island writes it when the player changes dimension.
    dim: Arc<AtomicU8>,
}

impl From<&RosterEntry> for Profile {
    fn from(entry: &RosterEntry) -> Self {
        Self {
            name: entry.name.clone(),
            uuid: entry.uuid,
            level: entry.permission_level,
            dim: Arc::default(),
        }
    }
}

impl Profile {
    pub(crate) fn set_level(&mut self, level: u8) {
        self.level = level;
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
        let dim = usize::from(profile.dim.load(Ordering::Relaxed));
        let subject = Subject {
            id,
            uuid: profile.uuid,
            name: &profile.name,
            level: profile.level,
            dim: DimId::from_index(dim).unwrap_or(DimId::Overworld),
        };
        Some(subject.allows(&self.session.hooks, key))
    }

    /// 玩家到了这个维度。 / The player is in this dimension now.
    pub(crate) fn entered(&self, id: PlayerId, dim: DimId) {
        if let Some(profile) = self.players.get(&id) {
            profile.dim.store(dim.index() as u8, Ordering::Relaxed);
        }
    }
}

/// 被问权限的玩家。 / The player whose permission is asked about.
#[derive(Clone, Copy)]
pub(crate) struct Subject<'a> {
    pub id: PlayerId,
    pub uuid: Uuid,
    pub name: &'a str,
    pub level: u8,
    pub dim: DimId,
}

impl<'a> Subject<'a> {
    pub(crate) fn of(player: &'a crate::player::Player, dim: DimId) -> Self {
        Self {
            id: player.id,
            uuid: player.uuid,
            name: &player.name,
            level: player.permission_level,
            dim,
        }
    }

    /// 只问提供者；没有意见是 `None`。 / Ask the provider alone; `None` when it abstains.
    pub(crate) fn ask(&self, hooks: &HookTable, key: &str) -> Option<bool> {
        let (high, low) = self.uuid.as_u64_pair();
        hooks.ask_provider(
            handle(self.id),
            abi::Uuid { high, low },
            self.name,
            self.level,
            self.dim.index() as u64,
            key,
        )
    }

    /// 提供者没有意见时看缺省等级，原版命令的节点也认。1.4 以前的提供者没有「没有意见」可答，
    /// 不拿原版的节点去问它。
    ///
    /// The default level decides when the provider abstains, vanilla nodes included. Providers
    /// older than 1.4 cannot abstain and are never asked about vanilla nodes.
    pub(crate) fn allows(&self, hooks: &HookTable, key: &str) -> bool {
        let own = hooks.permission_level(key);
        let needed = own.or_else(|| rights::vanilla_level(key));
        let asked = own.is_some() || needed.is_none() || hooks.provider_abstains();
        asked
            .then(|| self.ask(hooks, key))
            .flatten()
            .unwrap_or_else(|| needed.is_some_and(|needed| self.level >= needed))
    }
}

/// 全部节点：插件登记的按名字排在前面，原版命令和选择器在后。
/// Every node: those of plugins by name first, vanilla commands and selectors after them.
pub(crate) fn nodes(hooks: &HookTable) -> Vec<(String, u8)> {
    hooks
        .permission_nodes()
        .map(|(node, level)| (node.to_owned(), level))
        .chain(rights::vanilla_nodes().filter(|(node, _)| hooks.permission_level(node).is_none()))
        .collect()
}
