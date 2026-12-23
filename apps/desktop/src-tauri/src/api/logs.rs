//! 控制台：执行命令、翻旧日志、看崩溃报告。实时的日志在 [`crate::log_bridge`]。
//! The console: running commands, older logs and crash reports. Live lines are in
//! [`crate::log_bridge`].

use serde::Serialize;
use serde_json::Value;

use super::Context;
use crate::text::{Answer, not_yet};

/// 一行命令的结果。 / What one command came to.
#[derive(Debug, Serialize)]
pub struct Ran {
    ok: bool,
    output: Vec<String>,
}

pub async fn run_command(cx: Context<'_>, line: &str) -> Answer<Ran> {
    cx.backend.server.send_command(line).await?;
    Ok(Ran {
        ok: true,
        output: Vec::new(),
    })
}

pub async fn days(_: Context<'_>) -> Answer<Value> {
    not_yet()
}

pub async fn read(
    _: Context<'_>,
    _day: String,
    _offset: usize,
    _limit: usize,
    _query: String,
) -> Answer<Value> {
    not_yet()
}

pub async fn reports(_: Context<'_>) -> Answer<Value> {
    not_yet()
}

pub async fn read_report(_: Context<'_>, _name: String) -> Answer<Value> {
    not_yet()
}
