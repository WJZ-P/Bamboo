//! 岛的细看。约每秒一次的概况走实况，见 [`crate::live`]。
//! A closer look at one island. The once-a-second overview is live data; see [`crate::live`].

use serde_json::Value;

use super::Context;
use crate::text::{Answer, not_yet};

pub async fn survey(_: Context<'_>, _id: u32) -> Answer<Value> {
    not_yet()
}
