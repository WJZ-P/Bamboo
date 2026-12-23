//! 岛的细看。约每秒一次的概况走实况，见 [`crate::live`]。
//! A closer look at one island. The once-a-second overview is live data; see [`crate::live`].

use std::time::Duration;

use mc_bamboo_server::live::{IslandSurvey, SurveyError};

use super::Context;
use crate::text::{Answer, text};

/// 岛在自己的下一刻里数，平常马上就有；卡住的岛回不来，最多等这么久。
/// An island counts during its own next tick, normally at once. One that is stuck never returns, so
/// this is the longest wait.
const WAIT: Duration = Duration::from_secs(10);

pub async fn survey(cx: Context<'_>, id: u32) -> Answer<IslandSurvey> {
    let Some(server) = cx.backend.server.handle().await else {
        return Err(text!("服务器没有在运行。", "The server is not running."));
    };
    match tokio::time::timeout(WAIT, server.live().survey(id)).await {
        Ok(Ok(found)) => Ok(found),
        Ok(Err(SurveyError::Gone)) => Err(text!(
            "这个岛刚刚没了：上面的人都走了，或者和旁边的岛连到了一起。",
            "This island is gone: everyone left it, or it joined the one beside it."
        )),
        Ok(Err(SurveyError::Stopped)) => Err(text!("服务器正在停止。", "The server is stopping.")),
        Err(_) => Err(text!(
            "这个岛还卡在手上的一刻里，现在数不了。等它缓过来再试。",
            "This island is still stuck in its current tick and cannot be counted now. Try again \
             once it has recovered."
        )),
    }
}
