//! 从配置读取玩家权限。 / Load player permissions from configuration.

use bamboo_plugin::{PermissionPlayer, Plugin, Registrar, Status};
use std::collections::{BTreeMap, BTreeSet};

struct Permissions(BTreeMap<String, BTreeSet<String>>);

impl Plugin for Permissions {
    fn on_load(registrar: &Registrar) -> Result<Self, Status> {
        let text = std::fs::read_to_string(registrar.plugin_dir().join("config.toml"))
            .map_err(|_| Status::NOT_FOUND)?;
        let parsed: toml::Table = text.parse().map_err(|_| Status::INVALID)?;
        let players = parsed
            .get("players")
            .and_then(toml::Value::as_table)
            .ok_or(Status::INVALID)?;
        let mut grants = BTreeMap::new();
        for (player, nodes) in players {
            let nodes = nodes.as_array().ok_or(Status::INVALID)?;
            let nodes = nodes
                .iter()
                .map(|entry| entry.as_str().map(str::to_owned).ok_or(Status::INVALID))
                .collect::<Result<_, _>>()?;
            grants.insert(player.to_ascii_lowercase(), nodes);
        }
        match registrar.permission_provider(0) {
            Ok(()) | Err(Status::REFUSED) => Ok(Self(grants)),
            Err(status) => Err(status),
        }
    }

    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }

    fn on_permission(
        &self,
        player: PermissionPlayer<'_>,
        node: &str,
        _: u64,
    ) -> Result<bool, Status> {
        Ok(self
            .0
            .get(&player.name.to_ascii_lowercase())
            .is_some_and(|nodes| nodes.contains(node)))
    }
}

bamboo_plugin::export_plugin!(Permissions);
