//! 来过的人：名单、在线多久、死过几次、上次在哪，从存档里读。
//! Everyone who has been here, from the save: time played, deaths, where they were last.

use serde_json::Value;

use super::Context;
use crate::text::{Answer, not_yet};

pub async fn list(
    _: Context<'_>,
    _query: String,
    _cursor: Option<String>,
    _limit: usize,
) -> Answer<Value> {
    not_yet()
}

pub async fn detail(_: Context<'_>, _uuid: String) -> Answer<Value> {
    not_yet()
}
