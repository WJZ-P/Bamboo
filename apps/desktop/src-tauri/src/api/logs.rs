//! 控制台：执行命令、翻旧日志、看崩溃报告。实时的日志在 [`crate::log_bridge`]。
//! The console: running commands, older logs and crash reports. Live lines are in
//! [`crate::log_bridge`].

use std::{io, path::Path};

use mc_bamboo_server::log_files::{self, CrashReport, LogDay, LogPage};
use serde::Serialize;
use tokio::{sync::Semaphore, task};

use super::Context;
use crate::{
    host::server_directory,
    text::{Answer, Text, text},
};

/// 同时最多读这么多份旧日志：几百 MB 的要解压好几秒，不能把核都占了。
/// How many older logs are read at once: hundreds of megabytes take seconds to decompress and must
/// not take every core.
static READING: Semaphore = Semaphore::const_new(2);

/// 一行命令的结果。 / What one command came to.
#[derive(Debug, Serialize)]
pub struct Ran {
    ok: bool,
    output: Vec<String>,
}

pub async fn run_command(cx: Context<'_>, line: &str) -> Answer<Ran> {
    let answer = cx.backend.server.run_command(line).await?;
    Ok(Ran {
        ok: !answer.failed,
        output: answer.output,
    })
}

pub async fn days(cx: Context<'_>) -> Answer<Vec<LogDay>> {
    on_disk(cx, log_files::days).await
}

pub async fn read(
    cx: Context<'_>,
    day: String,
    offset: usize,
    limit: usize,
    query: String,
) -> Answer<LogPage> {
    let _turn = READING.acquire().await;
    on_disk(cx, move |root| {
        log_files::read(root, &day, offset, limit, &query)
    })
    .await?
    .ok_or_else(|| text!("没有这一天的日志", "There is no log of that day"))
}

pub async fn reports(cx: Context<'_>) -> Answer<Vec<CrashReport>> {
    on_disk(cx, log_files::reports).await
}

pub async fn read_report(cx: Context<'_>, name: String) -> Answer<String> {
    on_disk(cx, move |root| log_files::read_report(root, &name))
        .await?
        .ok_or_else(|| {
            text!(
                "没有这份崩溃报告，可能已经删掉了",
                "There is no such crash report; it may have been deleted"
            )
        })
}

async fn on_disk<T: Send + 'static>(
    cx: Context<'_>,
    read: impl FnOnce(&Path) -> io::Result<T> + Send + 'static,
) -> Answer<T> {
    let root = server_directory(cx.host)?;
    task::spawn_blocking(move || read(&root))
        .await
        .map_err(|error| text!("读取日志中断：{error}", "Reading the log failed: {error}"))?
        .map_err(|error| {
            let why = Text::from(error);
            Text::new(
                format!("读不了日志：{}", why.zh),
                format!("Cannot read the log: {}", why.en),
            )
        })
}
