//! 没装上的、运行中停用的插件记进大事记，服主不用去翻日志才知道。
//! Puts plugins that did not load or stopped working into the timeline, so that the owner need not
//! find out from the log.

use std::{collections::HashSet, time::Duration};

use mc_bamboo_plugin::Report;
use tokio_util::sync::CancellationToken;

use crate::{
    journal::Journal,
    timeline::{Event, PluginChange, Who},
};

/// 停用本来就很少见，隔几秒看一眼够了；看一眼是每个插件读一个原子布尔。
/// Plugins rarely stop, so a look every few seconds will do; it reads one atomic flag for each.
const EVERY: Duration = Duration::from_secs(2);
/// 原因是给作者看的原文，太长的在大事记里截短，全文在插件页。
/// The reason is meant for the author; a long one is cut here and whole on the plugin page.
const MAX_DETAIL: usize = 300;

pub(crate) async fn attend(
    report: Option<&Report>,
    journal: &Journal,
    ready: Option<CancellationToken>,
) {
    let Some(report) = report else {
        return;
    };
    // 没开起来的那次当面说过了。 / A start that failed was reported to whoever asked for it.
    if let Some(ready) = ready {
        ready.cancelled().await;
    }
    let mut told = HashSet::new();
    loop {
        for (index, id, reason) in report.failures() {
            if told.insert(index) {
                journal.record(&Event::Plugin {
                    by: Who::Auto,
                    plugin: id.to_owned(),
                    what: PluginChange::Failed,
                    detail: Some(brief(&reason)),
                });
            }
        }
        if !report.any_loaded() {
            return;
        }
        tokio::time::sleep(EVERY).await;
    }
}

fn brief(reason: &str) -> String {
    let line = reason.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(MAX_DETAIL) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_reasons_fit_on_one_line() {
        assert_eq!(brief("at line 3\n  |\n3 | x"), "at line 3 | 3 | x");
        let long = brief(&"错".repeat(MAX_DETAIL + 1));
        assert_eq!(long.chars().count(), MAX_DETAIL + 1);
    }
}
