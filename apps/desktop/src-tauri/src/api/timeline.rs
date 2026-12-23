//! 大事记的翻页。记和存在服务端那边，见 [`mc_bamboo_server::timeline`]。
//! Pages of the timeline; [`mc_bamboo_server::timeline`] records and keeps it.

use mc_bamboo_server::timeline::Page;

use super::Context;
use crate::text::Answer;

/// 一次最多给这么多条。 / The most entries in one page.
const MAX_PAGE: usize = 200;

pub async fn page(
    cx: Context<'_>,
    before: Option<u64>,
    limit: usize,
    kinds: Option<Vec<String>>,
) -> Answer<Page> {
    let timeline = cx.backend.timeline(cx.host)?;
    Ok(timeline.page(before, limit.min(MAX_PAGE), kinds.as_deref()))
}
