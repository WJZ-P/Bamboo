//! 性能的历史曲线，存法见 [`crate::history`]。每秒一次的采样和卡顿报告在 [`crate::metrics`]。
//! Performance over hours and days, kept by [`crate::history`]. The once-a-second samples and the
//! lag report are in [`crate::metrics`].

use std::sync::Arc;

use serde::Deserialize;
use tokio::task;

use super::Context;
use crate::{
    controller::now_ms,
    history::History,
    text::{Answer, text},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum HistoryRange {
    #[serde(rename = "10m")]
    TenMinutes,
    #[serde(rename = "1h")]
    Hour,
    #[serde(rename = "24h")]
    Day,
    #[serde(rename = "7d")]
    Week,
}

pub async fn history(cx: Context<'_>, range: HistoryRange, points: usize) -> Answer<History> {
    let backend = Arc::clone(cx.backend);
    task::spawn_blocking(move || backend.metrics.history.read(range, points, now_ms()))
        .await
        .map_err(|error| {
            text!(
                "读性能历史中断：{error}",
                "Reading the history failed: {error}"
            )
        })
}
