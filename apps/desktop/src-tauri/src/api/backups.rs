//! 备份页：列出、做一份、检查、恢复、删掉。要一阵的都开成 [`crate::jobs`] 里的一件事。
//! The backup page: list, make, check, restore and delete. Whatever takes a while becomes one of
//! the [`crate::jobs`].

use mc_bamboo_server::{
    backup::{self, BackupInfo},
    timeline::Event,
};
use serde_json::Value;
use tokio::task;
use tracing::info;

use super::Context;
use crate::{
    host::{WHO, server_directory},
    jobs::{Job, JobHandle, JobKind, JobStep},
    text::{Answer, Text, not_yet, text},
};

pub async fn list(cx: Context<'_>) -> Answer<Vec<BackupInfo>> {
    let root = server_directory(cx.host)?;
    task::spawn_blocking(move || backup::list(&root))
        .await
        .map_err(|error| text!("查询备份中断：{error}", "Listing backups failed: {error}"))?
        .map_err(|error| Text::from(error.to_string()))
}

pub async fn status(_: Context<'_>) -> Answer<Value> {
    not_yet()
}

/// 给停着的世界做一份备份。锁交给干活的线程，网页关掉也不会放开服的进来。
/// Back up the stopped world. The guard moves into the worker, so closing the page lets no
/// start in.
pub async fn create(cx: Context<'_>, world: String) -> Answer<Job> {
    let guard = cx
        .backend
        .server
        .claim_stopped_world(text!(
            "请先停止服务器，等存盘完成后再备份。",
            "Stop the server and wait for it to save before making a backup."
        ))
        .await?;
    let root = server_directory(cx.host)?;
    let timeline = cx.backend.timeline(cx.host)?.clone();
    start(cx, JobKind::Backup, JobStep::Packing, move |job| {
        let _guard = guard;
        let made = backup::create_if_current(&root, Some(&world)).map_err(|e| e.to_string());
        timeline.record(&Event::Backup {
            ok: made.is_ok(),
            auto: false,
            name: made.as_ref().ok().map(|info| info.name.clone()),
            bytes: made.as_ref().map_or(0, |info| info.size),
            error: made.as_ref().err().cloned(),
        });
        job.finish(made.map(drop).map_err(Text::from));
    })
}

/// 只读的检查，开着服也能做。 / A read-only check, possible on a live server.
pub async fn verify(cx: Context<'_>, name: String) -> Answer<Job> {
    let guard = cx.backend.server.claim_verification()?;
    let root = server_directory(cx.host)?;
    start(cx, JobKind::Verify, JobStep::Checking, move |job| {
        let _guard = guard;
        let checked = backup::verify(&root, &name);
        job.finish(checked.map(drop).map_err(|e| Text::from(e.to_string())));
    })
}

pub async fn delete(_: Context<'_>, _name: String) -> Answer<Value> {
    not_yet()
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
    start(cx, JobKind::Restore, JobStep::Unpacking, move |job| {
        let _guard = guard;
        let restored = backup::restore(&root, &name, Some(&world));
        if let Ok(done) = &restored {
            info!(world = %done.world, kept = ?done.kept, "world restored from a backup");
            timeline.record(&Event::Restored {
                name,
                kept_as: done.kept.clone(),
                by: WHO,
            });
        }
        job.finish(restored.map(drop).map_err(|e| Text::from(e.to_string())));
    })
}

pub async fn reveal(_: Context<'_>, _name: String) -> Answer<Value> {
    not_yet()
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
