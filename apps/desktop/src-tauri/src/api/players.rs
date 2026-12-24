//! 谁在线，和一个人身上有什么。位置、血量这些每秒在变的走实况，见 [`crate::live`]。
//! Who is online, and what a player carries. Positions, health and the like change every second;
//! see [`crate::live`].

use std::time::Duration;

use mc_bamboo_server::{config_files, known_players::PlayerInventory};
use tokio::{task, time::timeout};
use uuid::Uuid;

use super::Context;
use crate::{
    host::server_directory,
    live::PlayersFrame,
    text::{Answer, text},
};

/// 他的岛停下来就有，平常不到一刻；卡住时最多等这么久，然后看存档。
/// There as soon as the player's island pauses, normally within a tick. If it is stuck this is the
/// longest wait before the save is used instead.
const WAIT: Duration = Duration::from_secs(5);

/// 世界里的人，和最后推出去的那份一样；没在运行时是空的。
/// Whoever is in the world, the same as was pushed last; empty while the server is stopped.
pub fn list(cx: Context<'_>) -> PlayersFrame {
    cx.backend.watchers.players()
}

/// 在线的看现在，别人看存档；只看不改。 / Right now for those online, else as saved. Read only.
pub async fn inventory(cx: Context<'_>, uuid: String) -> Answer<PlayerInventory> {
    let unknown = || {
        text!(
            "没有这个人的存档，看不到他带着什么。",
            "There is no save for this player, so what they carry is unknown."
        )
    };
    let uuid = uuid.parse::<Uuid>().map_err(|_| unknown())?;
    let root = server_directory(cx.host)?;
    let (mut carried, mut running) = (None, None);
    if let Some(server) = cx.backend.server.handle().await {
        let asked = timeout(WAIT, server.carried(uuid)).await;
        carried = asked.ok().and_then(Result::ok);
        // 设置里的世界名可能改了还没重启。 / The settings may name a world for the next start.
        running = server.world().map(|(path, _)| path.to_owned());
    }
    task::spawn_blocking(move || {
        if let Some(live) = carried
            .as_ref()
            .and_then(|carried| PlayerInventory::live(uuid, carried))
        {
            return Ok(live);
        }
        let world = match running {
            Some(world) => world,
            None => {
                let files = config_files::read(&root).map_err(|error| {
                    text!(
                        "读取配置文件失败：{error}",
                        "Cannot read the settings: {error}"
                    )
                })?;
                config_files::world_dir(&root, &files)
            }
        };
        let tables = carried.as_ref().map(|carried| &carried.world);
        PlayerInventory::saved(&world, uuid, tables).ok_or_else(unknown)
    })
    .await
    .map_err(|error| text!("读取存档中断：{error}", "Reading the save failed: {error}"))?
}
