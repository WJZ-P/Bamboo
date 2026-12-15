//! 给插件快照看的统计，JSON 文本。 / Statistics for the plugin snapshot, as JSON text.
use crate::{clock, host};
use std::fmt::Write;

fn quoted(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// 当前装着的全部 guest。没有装载时 `guests` 为空。
/// Every loaded guest; `guests` is empty while nothing is loaded.
pub(crate) fn render() -> String {
    let mut out = String::from("{\"clock_ticks\":");
    let _ = write!(
        out,
        "{},\"clock_wakeups\":{},\"guests\":[",
        clock::ticks(),
        clock::wakeups()
    );
    let mut first = true;
    for guest in host::guests() {
        if !std::mem::take(&mut first) {
            out.push(',');
        }
        let stats = guest.stats();
        out.push_str("{\"id\":");
        quoted(&guest.shared.id, &mut out);
        out.push_str(",\"version\":");
        quoted(&guest.version, &mut out);
        let _ = write!(
            out,
            ",\"instances\":\"{}\",\"state\":\"{}\",\"reason\":",
            match guest.instances {
                crate::guest::Instances::Pooled => "pooled",
                crate::guest::Instances::Single => "single",
            },
            if guest.shared.disabled() {
                "disabled"
            } else {
                "enabled"
            },
        );
        quoted(&guest.shared.failure().unwrap_or_default(), &mut out);
        let _ = write!(
            out,
            ",\"slots\":{},\"live\":{},\"calls\":{},\"other_slot\":{},\"waited\":{},\
             \"wait_nanos\":{},\"wait_max_nanos\":{},\"timeouts\":{},\"nested_skips\":{},\
             \"pending_tasks\":{}}}",
            stats.slots,
            stats.live,
            stats.calls,
            stats.other_slot,
            stats.waited,
            stats.wait_nanos,
            stats.wait_max_nanos,
            stats.timeouts,
            stats.nested_skips,
            guest.shared.tasks.lock().live(),
        );
    }
    out.push_str("]}");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_escaped_for_json() {
        let mut out = String::new();
        quoted("a\"b\\c\nd\u{1}", &mut out);
        assert_eq!(out, "\"a\\\"b\\\\c\\nd\\u0001\"");
    }

    #[test]
    fn nothing_loaded_renders_an_empty_list() {
        assert!(render().ends_with("\"guests\":[]}"));
    }
}
