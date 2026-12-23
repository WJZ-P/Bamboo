//! 性能的历史曲线。每秒一次的采样和卡顿报告在 [`crate::metrics`]。
//! Performance over hours and days. The once-a-second samples and the lag report are in
//! [`crate::metrics`].

use serde::Deserialize;
use serde_json::Value;

use super::Context;
use crate::text::{Answer, not_yet};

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

pub async fn history(_: Context<'_>, _range: HistoryRange, _points: usize) -> Answer<Value> {
    not_yet()
}
