//! 备份页：列出、做一份、检查、恢复、删掉、交给用户。要一阵的都开成 [`crate::jobs`] 里的一件事。
//! The backup page: list, make, check, restore, delete and hand over. Whatever takes a while
//! becomes one of the [`crate::jobs`].

use std::{io, ops::ControlFlow, time::Duration};

use mc_bamboo_server::{
    backup::{self, BackupInfo, Plan},
    config_files,
    timeline::{Event, Timeline},
};
use serde::Serialize;
use tokio::task;
use tracing::info;

use super::Context;
use crate::{
    host::{self, WHO, server_directory},
    jobs::{Job, JobHandle, JobKind, JobStep},
    text::{Answer, Text, text},
};

/// 界面上的 `BackupStatus` 和它一一对应。 / Matches `BackupStatus` in the UI.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    every_hours: u64,
    keep: usize,
    next_at_ms: Option<u64>,
    last: Option<BackupInfo>,
    last_error: Option<LastError>,
    world_bytes: Option<u64>,
    disk_free: u64,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct LastError {
    at_ms: u64,
    error: Text,
}

/// 给用户的下载地址；桌面端已经在文件夹里选中了，没有地址。
/// The address to download from; none on the desktop, where the file is now selected in its folder.
#[derive(Debug, Serialize)]
pub struct Revealed {
    url: Option<String>,
}

pub async fn list(cx: Context<'_>) -> Answer<Vec<BackupInfo>> {
    let root = server_directory(cx.host)?;
    on_disk(move || backup::list(&root).map_err(Text::from)).await
}

pub async fn status(cx: Context<'_>) -> Answer<Status> {
    let root = server_directory(cx.host)?;
    let timeline = cx.backend.timeline(cx.host)?.clone();
    let running = cx.backend.server.handle().await;
    on_disk(move || {
        let files = config_files::read(&root).map_err(|error| {
            text!(
                "读取配置文件失败：{error}",
                "Cannot read the settings: {error}"
            )
        })?;
        // 改了还没重启的，正在跑的那台照旧的来。
        // Settings changed but waiting for a restart do not count for the running server.
        let plan = running.as_ref().and_then(|server| server.backup_plan());
        let plan = plan.unwrap_or(Plan {
            interval: Duration::from_secs(files.bamboo.backup_interval_hours as u64 * 3600),
            keep: files.bamboo.backup_keep,
            next_at_ms: None,
        });
        let (world, level) = match running.as_ref().and_then(|server| server.world()) {
            Some((path, name)) => (path.to_owned(), name.to_owned()),
            None => (
                config_files::world_dir(&root, &files),
                files.official.level_name,
            ),
        };
        let backups = backup::list(&root)?;
        Ok(Status {
            every_hours: plan.interval.as_secs() / 3600,
            keep: plan.keep,
            next_at_ms: plan.next_at_ms,
            last: backups.into_iter().find(|backup| backup.world == level),
            last_error: last_error(&timeline),
            world_bytes: world.is_dir().then(|| backup::directory_size(&world)),
            disk_free: backup::free_space(&root).unwrap_or(0),
        })
    })
    .await
}

/// 最近一次备份没做成的话，是什么时候、为什么；之后又做成了就没有。
/// When and why the latest backup failed; nothing once one has succeeded since.
fn last_error(timeline: &Timeline) -> Option<LastError> {
    let mut found = None;
    timeline.walk(|event| {
        if event["kind"] != "backup" {
            return ControlFlow::Continue(());
        }
        let error = &event["error"];
        if let (Some(zh), Some(en)) = (error["zh"].as_str(), error["en"].as_str()) {
            found = Some(LastError {
                at_ms: event["atMs"].as_u64().unwrap_or(0),
                error: Text::new(zh.to_owned(), en.to_owned()),
            });
        }
        ControlFlow::Break(())
    });
    found
}

/// 现在就做一份。开着服时游戏照常，和自动备份走同一条路；停着时占住世界，开服的进不来。
///
/// Back up now. A running server keeps playing and takes the path of the automatic backups; a
/// stopped world is claimed so that no start gets in.
pub async fn create(cx: Context<'_>, world: String) -> Answer<Job> {
    let timeline = cx.backend.timeline(cx.host)?.clone();
    let conclude = move |job: JobHandle, made: io::Result<BackupInfo>| {
        // 自己取消的不算出了什么事。 / Cancelling is not something that went wrong.
        if made.is_ok() || !job.cancelled() {
            timeline.record(&Event::backup(false, &made));
        }
        job.finish(made.map(drop).map_err(Text::from));
    };
    if let Some(server) = cx.backend.server.handle().await {
        let backup = server.claim_backup(&world)?;
        return start(cx, JobKind::Backup, JobStep::Saving, move |mut job| {
            let made = backup.run(&mut job);
            conclude(job, made);
        });
    }
    let guard = cx
        .backend
        .server
        .claim_stopped_world(text!(
            "服务器正在启动或者存盘，等它好了再备份。",
            "The server is starting or saving. Back up when it is done."
        ))
        .await?;
    let root = server_directory(cx.host)?;
    start(cx, JobKind::Backup, JobStep::Packing, move |mut job| {
        let _guard = guard;
        let made = backup::create_if_current(&root, Some(&world), &mut job);
        conclude(job, made);
    })
}

/// 只读的检查，开着服也能做。 / A read-only check, possible on a live server.
pub async fn verify(cx: Context<'_>, name: String) -> Answer<Job> {
    let guard = cx.backend.server.claim_verification()?;
    let root = server_directory(cx.host)?;
    start(cx, JobKind::Verify, JobStep::Checking, move |mut job| {
        let _guard = guard;
        let checked = backup::verify(&root, &name, &mut job);
        job.finish(checked.map(drop).map_err(Text::from));
    })
}

pub async fn delete(cx: Context<'_>, name: String) -> Answer<()> {
    if cx.backend.server.world_claimed() {
        return Err(text!(
            "正在备份或恢复世界，做完再删。",
            "A backup or restore is running. Delete it when that is done."
        ));
    }
    let root = server_directory(cx.host)?;
    on_disk(move || {
        backup::delete(&root, &name)?;
        info!(backup = name, by = ?WHO, "deleted a world backup");
        Ok(())
    })
    .await
}

/// 用一份备份换掉现在的世界，旧世界改名留在旁边。`world` 是确认框里写给用户看的那个世界，
/// 和设置里现在的对不上就不动。
///
/// Swap a backup in for the current world, which is kept under a new name. `world` is the one
/// the user confirmed; a different current setting refuses.
pub async fn restore(cx: Context<'_>, name: String, world: String) -> Answer<Job> {
    let guard = cx
        .backend
        .server
        .claim_stopped_world(text!(
            "请先停止服务器，等存盘完成后再恢复。",
            "Stop the server and wait for it to save before restoring."
        ))
        .await?;
    let root = server_directory(cx.host)?;
    let timeline = cx.backend.timeline(cx.host)?.clone();
    let map = cx.backend.map.clone();
    start(cx, JobKind::Restore, JobStep::Unpacking, move |mut job| {
        let _guard = guard;
        // Windows 上目录里有文件开着就换不了。 / Windows cannot move a folder with open files.
        let _still = map.pause();
        let restored = backup::restore(&root, &name, Some(&world), &mut job);
        if let Ok(done) = &restored {
            info!(world = %done.world, kept = ?done.kept, "world restored from a backup");
            timeline.record(&Event::Restored {
                name,
                kept_as: done.kept.clone(),
                by: WHO,
            });
        }
        job.finish(restored.map(drop).map_err(Text::from));
    })
}

pub async fn reveal(cx: Context<'_>, name: String) -> Answer<Revealed> {
    let root = server_directory(cx.host)?;
    on_disk(move || {
        let url = host::hand_over(&root, &name)?;
        Ok(Revealed { url })
    })
    .await
}

async fn on_disk<T: Send + 'static>(
    work: impl FnOnce() -> Answer<T> + Send + 'static,
) -> Answer<T> {
    task::spawn_blocking(work).await.map_err(|error| {
        text!(
            "读取备份中断：{error}",
            "Reading the backups failed: {error}"
        )
    })?
}

/// 在自己的线程上做一件事，马上返回它开头的样子。
/// Do the work on a thread of its own and return the job as it starts.
fn start(
    cx: Context<'_>,
    kind: JobKind,
    step: JobStep,
    work: impl FnOnce(JobHandle) + Send + 'static,
) -> Answer<Job> {
    let handle = cx.backend.jobs.begin(cx.host, kind, step);
    let job = handle.job();
    task::spawn_blocking(move || work(handle));
    job.ok_or_else(|| Text::new("任务没有开始", "The job did not start"))
}
