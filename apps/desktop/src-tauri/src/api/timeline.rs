//! 大事记的翻页。记和存在服务端那边，见 [`mc_bamboo_server::timeline`]。
//! Pages of the timeline; [`mc_bamboo_server::timeline`] records and keeps it.

use mc_bamboo_server::timeline::Page;
use tokio::task;

use super::Context;
use crate::text::{Answer, text};

/// 一次最多给这么多条。 / The most entries in one page.
const MAX_PAGE: usize = 200;

/// 翻得早了要读文件，放在能等的线程上。 / Early pages read files, on a thread that may wait.
pub async fn page(
    cx: Context<'_>,
    before: Option<u64>,
    limit: usize,
    kinds: Option<Vec<String>>,
) -> Answer<Page> {
    let timeline = cx.backend.timeline(cx.host)?.clone();
    task::spawn_blocking(move || timeline.page(before, limit.min(MAX_PAGE), kinds.as_deref()))
        .await
        .map_err(|error| {
            text!(
                "读大事记中断：{error}",
                "Reading the timeline failed: {error}"
            )
        })
}
