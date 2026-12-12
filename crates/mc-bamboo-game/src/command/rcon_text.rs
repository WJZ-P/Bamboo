//! 按专用服务端的语言表展开远程控制台文本。
//! Resolve remote console components using the dedicated server language.

use mc_bamboo_nbt::Tag;
use std::{collections::HashMap, sync::LazyLock};

static LANGUAGE: LazyLock<HashMap<String, String>> = LazyLock::new(|| {
    serde_json::from_str(mc_bamboo_data::SERVER_LANGUAGE).expect("内置语言表应为字符串映射")
});

pub(crate) fn append(tag: &Tag, out: &mut String) {
    match tag {
        Tag::String(s) => out.push_str(s),
        Tag::Byte(v) => out.push_str(&v.to_string()),
        Tag::Short(v) => out.push_str(&v.to_string()),
        Tag::Int(v) => out.push_str(&v.to_string()),
        Tag::Long(v) => out.push_str(&v.to_string()),
        Tag::Float(v) => out.push_str(&mc_bamboo_nbt::java_float_to_string(*v)),
        Tag::Double(v) => out.push_str(&mc_bamboo_nbt::java_double_to_string(*v)),
        Tag::List(rows) => rows.iter().for_each(|row| append(row, out)),
        Tag::Compound(rows) => {
            let field = |key| rows.iter().find(|(k, _)| k == key).map(|(_, v)| v);
            if let Some(Tag::String(key)) = field("translate") {
                let fallback = match field("fallback") {
                    Some(Tag::String(s)) => s,
                    _ => key,
                };
                let format = LANGUAGE.get(key).unwrap_or(fallback);
                let args = match field("with") {
                    Some(Tag::List(args)) => args.as_slice(),
                    _ => &[],
                };
                let start = out.len();
                if format_into(format, args, out).is_none() {
                    out.truncate(start);
                    out.push_str(format);
                }
            } else if let Some(text) = field("text").or_else(|| field("keybind")) {
                append(text, out);
            }
            if let Some(extra) = field("extra") {
                append(extra, out);
            }
        }
        _ => {}
    }
}

fn format_into(mut pattern: &str, args: &[Tag], out: &mut String) -> Option<()> {
    let mut sequential = 0;
    while let Some((prefix, mut tail)) = pattern.split_once('%') {
        out.push_str(prefix);
        if let Some(rest) = tail.strip_prefix('%') {
            out.push('%');
            pattern = rest;
            continue;
        }
        let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
        let index = if digits != 0 && tail[digits..].starts_with('$') {
            let index = tail[..digits].parse::<usize>().ok()?.checked_sub(1)?;
            tail = &tail[digits + 1..];
            index
        } else {
            sequential += 1;
            sequential - 1
        };
        let width = tail
            .bytes()
            .take_while(|b| b.is_ascii_digit() || *b == b'.')
            .count();
        let (specifier, rest) = tail[width..].split_at_checked(1)?;
        if !matches!(specifier, "d" | "f") && !(width == 0 && specifier == "s") {
            return None;
        }
        append(args.get(index)?, out);
        pattern = rest;
    }
    out.push_str(pattern);
    Some(())
}
