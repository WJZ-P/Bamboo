//! 谁在线。位置、血量这些每秒在变的走实况，见 [`crate::live`]。
//! Who is online. Positions, health and the like change every second; see [`crate::live`].

use serde_json::Value;

use super::Context;
use crate::text::{Answer, not_yet};

pub async fn list(_: Context<'_>) -> Answer<Value> {
    not_yet()
}
