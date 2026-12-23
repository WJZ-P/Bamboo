//! 来过的人：名单、在线多久、死过几次、上次在哪，从存档里读，见
//! [`mc_bamboo_server::known_players`]。
//! Everyone who has been here, from the save: time played, deaths, where they were last. See
//! [`mc_bamboo_server::known_players`].

use std::{io, time::Duration};

use mc_bamboo_server::{
    config_files,
    known_players::{KnownPage, PlayerDetail, Sources},
    saved_rosters,
};
use serde_json::Value;
use tokio::{task, time::timeout};
use uuid::Uuid;

use super::Context;
use crate::{
    host::server_directory,
    text::{Answer, Text, text},
};

/// 名单在世界线程手里，它忙不过来时用文件里的，差的只是刚改的那一条。
/// The world thread has the lists. While it is too busy the files serve, short of the latest change.
const ROSTER_WAIT: Duration = Duration::from_secs(2);

pub async fn list(
    cx: Context<'_>,
    query: String,
    cursor: Option<String>,
    limit: usize,
) -> Answer<KnownPage> {
    look(cx, move |sources| {
        sources.page(&query, cursor.as_deref(), limit)
    })
    .await
}

pub async fn detail(cx: Context<'_>, uuid: String) -> Answer<PlayerDetail> {
    let unknown = || {
        text!(
            "没有这个人来过的记录",
            "There is no record of this player having been here"
        )
    };
    let uuid = uuid.parse::<Uuid>().map_err(|_| unknown())?;
    look(cx, move |sources| sources.detail(uuid))
        .await?
        .ok_or_else(unknown)
}

async fn look<T: Send + 'static>(
    cx: Context<'_>,
    read: impl FnOnce(Sources<'_>) -> io::Result<T> + Send + 'static,
) -> Answer<T> {
    let root = server_directory(cx.host)?;
    let timeline = cx.backend.timeline(cx.host)?.clone();
    let online = cx.backend.watchers.players().names();
    let (mut rosters, mut running) = (None, None);
    if let Some(server) = cx.backend.server.handle().await {
        let asked = timeout(ROSTER_WAIT, server.rosters(None)).await;
        rosters = asked.ok().and_then(Result::ok);
        // 设置里的世界名可能改了还没重启。 / The settings may name a world for the next start.
        running = server.world().map(|(path, _)| path.to_owned());
    }
    task::spawn_blocking(move || {
        let files = config_files::read(&root).map_err(|error| {
            text!(
                "读取配置文件失败：{error}",
                "Cannot read the settings: {error}"
            )
        })?;
        let rosters: Value = rosters.unwrap_or_else(|| saved_rosters(&root, &files));
        read(Sources {
            server_dir: &root,
            world_dir: &running.unwrap_or_else(|| config_files::world_dir(&root, &files)),
            rosters: &rosters,
            online: &online,
            timeline: Some(&timeline),
        })
        .map_err(Text::from)
    })
    .await
    .map_err(|error| text!("读取存档中断：{error}", "Reading the save failed: {error}"))?
}
