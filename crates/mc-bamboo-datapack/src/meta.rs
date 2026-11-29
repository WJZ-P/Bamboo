//! `pack.mcmeta`：`pack`、`features`、`overlays`、`filter` 四段。
//!
//! `pack.mcmeta`: the `pack`, `features`, `overlays` and `filter` sections.

use std::path::Path;

use regex::Regex;
use serde_json::{Map, Value};
use tracing::{error, warn};

use crate::format::{Compatibility, DATA_PACK_FORMAT, Intermediary, LAST_PRE_MINOR, PackFormat};

/// 元数据文件名。
///
/// The metadata file name.
pub const FILE_NAME: &str = "pack.mcmeta";

/// 官方 `ResourceFilterSection`：一组 `{namespace?, path?}` 正则。
///
/// 官方用 `Pattern::asPredicate`，是「找得到」而不是「整串匹配」。正则方言是
/// java.util.regex，这里用 `regex` crate，常见写法两边一样，回溯引用等写法这里不支持。
///
/// Official `ResourceFilterSection`: a list of `{namespace?, path?}` patterns.
///
/// The official code uses `Pattern::asPredicate`, which is "find", not "match the whole
/// string". The dialect is java.util.regex; this uses the `regex` crate, which agrees on
/// common patterns but has no backreferences or look-around.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    blocks: Vec<(Option<Regex>, Option<Regex>)>,
}

impl Filter {
    /// 官方 `isNamespaceFiltered`：任何一条的命名空间正则命中（没写算命中）。
    ///
    /// Official `isNamespaceFiltered`: any entry's namespace pattern matches (a missing
    /// pattern always matches).
    pub fn namespace_filtered(&self, namespace: &str) -> bool {
        self.blocks.iter().any(|(pattern, _)| {
            pattern
                .as_ref()
                .is_none_or(|regex| regex.is_match(namespace))
        })
    }

    /// 官方 `isPathFiltered`：任何一条的路径正则命中。注意它和命名空间那条是各查各的，
    /// 不要求同一条两项都命中。
    ///
    /// Official `isPathFiltered`: any entry's path pattern matches. It is checked
    /// independently of the namespace check, not per entry.
    pub fn path_filtered(&self, path: &str) -> bool {
        self.blocks
            .iter()
            .any(|(_, pattern)| pattern.as_ref().is_none_or(|regex| regex.is_match(path)))
    }

    fn read(section: &Value) -> Result<Self, String> {
        let entries = section
            .get("block")
            .and_then(Value::as_array)
            .ok_or("No key block")?;
        let pattern = |entry: &Value, key: &str| match entry.get(key) {
            None => Ok(None),
            Some(Value::String(text)) => Regex::new(text)
                .map(Some)
                .map_err(|error| format!("Invalid regex pattern '{text}': {error}")),
            Some(other) => Err(format!("Not a string: {other}")),
        };
        let blocks = entries
            .iter()
            .map(|entry| Ok((pattern(entry, "namespace")?, pattern(entry, "path")?)))
            .collect::<Result<Vec<_>, String>>()?;
        Ok(Self { blocks })
    }
}

/// 一个包读出来的元数据（官方 `Pack.Metadata` 加过滤器）。
///
/// One pack's metadata (official `Pack.Metadata` plus the filter).
#[derive(Debug, Clone)]
pub struct PackMeta {
    /// `pack.description`：文本组件的 JSON。
    ///
    /// `pack.description`: the JSON of a text component.
    pub description: Value,
    pub compatibility: Compatibility,
    /// `features.enabled`：这个包要求的 feature flag。
    ///
    /// `features.enabled`: the feature flags this pack requests.
    pub features: Vec<String>,
    /// 适用当前版本的覆盖层目录，按文件里的顺序；后面的优先。
    ///
    /// Overlay directories that apply to this version, in file order; later ones win.
    pub overlays: Vec<String>,
    pub filter: Option<Filter>,
}

/// 读一个目录包的 `pack.mcmeta`。读不了、不是 JSON 对象、没有 `pack` 段时返回 `None`
/// 并记一条警告（官方 `Pack.readPackMetadata`）。
///
/// Read a directory pack's `pack.mcmeta`. Returns `None` with a warning when it cannot
/// be read, is not a JSON object or has no `pack` section (official
/// `Pack.readPackMetadata`).
pub fn read(root: &Path, id: &str) -> Option<PackMeta> {
    let text = match std::fs::read(root.join(FILE_NAME)) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) => {
            warn!("Failed to read pack {id} metadata: {error}");
            return None;
        }
    };
    parse(&text, id)
}

/// 解析 `pack.mcmeta` 的文本。
///
/// Parse the text of a `pack.mcmeta`.
pub fn parse(text: &str, id: &str) -> Option<PackMeta> {
    let root: Map<String, Value> = match serde_json::from_str(text) {
        Ok(root) => root,
        Err(error) => {
            warn!("Failed to read pack {id} metadata: {error}");
            return None;
        }
    };
    let Some(pack) = root.get("pack") else {
        warn!("Missing metadata in pack {id}");
        return None;
    };
    match sections(&root, pack, id) {
        Ok(meta) => Some(meta),
        Err(error) => {
            warn!("Failed to read pack {id} metadata: {error}");
            None
        }
    }
}

fn sections(root: &Map<String, Value>, pack: &Value, id: &str) -> Result<PackMeta, String> {
    let fields = pack.as_object().ok_or("Not a JSON object: pack")?;
    let description = description(fields)?;
    // 格式校验不过时官方换成只读 `description` 的回退编解码器，范围是 `Integer.MAX_VALUE`，
    // 兼容性算 `UNKNOWN`。
    // When the format check fails the official code falls back to a codec that reads only
    // `description`; the range is `Integer.MAX_VALUE` and the compatibility `UNKNOWN`.
    let compatibility = match crate::format::pack_range(fields) {
        Ok(range) => Compatibility::for_version(range, DATA_PACK_FORMAT),
        Err(error) => {
            warn!("Error reading pack metadata, attempting fallback type: {error}");
            Compatibility::Unknown
        }
    };
    let features = root.get("features").map(features).transpose()?;
    let overlays = root.get("overlays").map(overlays).transpose()?;
    // 过滤器在建资源管理器时才读，坏了只记一条错误（`getPackFilterSection`）。
    // The filter is read when the resource manager is built; a broken one is only logged
    // (`getPackFilterSection`).
    let filter = root.get("filter").and_then(|section| {
        Filter::read(section)
            .inspect_err(|_| error!("Failed to get filter section from pack {id}"))
            .ok()
    });
    Ok(PackMeta {
        description,
        compatibility,
        features: features.unwrap_or_default(),
        overlays: overlays.unwrap_or_default(),
        filter,
    })
}

/// `description` 必须是文本组件：字符串、非空列表或者对象。
///
/// `description` must be a text component: a string, a non-empty list or an object.
fn description(pack: &Map<String, Value>) -> Result<Value, String> {
    match pack.get("description") {
        Some(value @ (Value::String(_) | Value::Object(_))) => Ok(value.clone()),
        Some(value @ Value::Array(items)) if !items.is_empty() => Ok(value.clone()),
        Some(other) => Err(format!("Not a text component: {other}")),
        None => Err("No key description".to_owned()),
    }
}

/// 官方 `FeatureFlagsMetadataSection`：`enabled` 是标识符列表。
///
/// Official `FeatureFlagsMetadataSection`: `enabled` is a list of identifiers.
fn features(section: &Value) -> Result<Vec<String>, String> {
    let enabled = section
        .get("enabled")
        .and_then(Value::as_array)
        .ok_or("No key enabled")?;
    enabled
        .iter()
        .map(|flag| {
            flag.as_str()
                .and_then(crate::ident::parse)
                .ok_or_else(|| format!("Not a valid feature flag: {flag}"))
        })
        .collect()
}

/// 官方 `OverlayMetadataSection.overlaysForVersion`：校验全部条目，留下适用当前版本的。
///
/// Official `OverlayMetadataSection.overlaysForVersion`: validate every entry and keep
/// those that apply to this version.
fn overlays(section: &Value) -> Result<Vec<String>, String> {
    let entries = section
        .get("entries")
        .and_then(Value::as_array)
        .ok_or("No key entries")?;
    let mut parsed = Vec::with_capacity(entries.len());
    for entry in entries {
        let fields = entry
            .as_object()
            .ok_or("Not a JSON object: overlay entry")?;
        let directory = fields
            .get("directory")
            .and_then(Value::as_str)
            .ok_or("No key directory")?;
        if !valid_overlay_directory(directory) {
            return Err(format!("{directory} is not accepted directory name"));
        }
        parsed.push((Intermediary::read_overlay(fields)?, directory));
    }
    // 官方 `PackFormat.validateHolderList`。
    // Official `PackFormat.validateHolderList`.
    let lowest = parsed
        .iter()
        .map(|(format, _)| format.effective_min_major())
        .min()
        .unwrap_or(i32::MAX);
    let mut applicable = Vec::new();
    for (format, directory) in parsed {
        if format.min.is_none() && format.max.is_none() && format.supported.is_none() {
            warn!("Unknown or broken overlay entry {directory}");
            continue;
        }
        let context = format!("Overlay \"{directory}\"");
        let range = format.validate(false, lowest <= LAST_PRE_MINOR, &context, "formats")?;
        if in_range(range, DATA_PACK_FORMAT) {
            applicable.push(directory.to_owned());
        }
    }
    Ok(applicable)
}

fn in_range(range: (PackFormat, PackFormat), value: PackFormat) -> bool {
    range.0 <= value && value <= range.1
}

/// 官方 `OverlayMetadataSection.DIR_VALIDATOR`：`[-_a-zA-Z0-9.]+`。
///
/// Official `OverlayMetadataSection.DIR_VALIDATOR`: `[-_a-zA-Z0-9.]+`.
fn valid_overlay_directory(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_current_pack_is_compatible() {
        let meta = parse(
            r#"{"pack": {"description": "hi", "min_format": 121, "max_format": 121}}"#,
            "file/a",
        )
        .expect("元数据有效");
        assert_eq!(meta.compatibility, Compatibility::Compatible);
        assert_eq!(meta.description, Value::String("hi".to_owned()));
        assert!(meta.overlays.is_empty() && meta.features.is_empty() && meta.filter.is_none());
    }

    #[test]
    fn a_bad_format_falls_back_to_unknown_but_a_missing_section_drops_the_pack() {
        let fallback = parse(r#"{"pack": {"description": {"text": "x"}}}"#, "file/a");
        assert_eq!(
            fallback.map(|meta| meta.compatibility),
            Some(Compatibility::Unknown)
        );
        assert!(parse(r#"{"pack": {"pack_format": 48}}"#, "file/a").is_none());
        assert!(parse(r#"{"other": {}}"#, "file/a").is_none());
        assert!(parse("[]", "file/a").is_none());
        assert!(parse("not json", "file/a").is_none());
    }

    #[test]
    fn overlays_keep_file_order_and_only_matching_versions() {
        let text = r#"{
            "pack": {"description": "x", "min_format": 100, "max_format": 130},
            "overlays": {"entries": [
                {"directory": "old", "min_format": 100, "max_format": 110},
                {"directory": "now", "min_format": 121, "max_format": 121},
                {"directory": "wide", "min_format": 100, "max_format": 130}
            ]}
        }"#;
        let meta = parse(text, "file/a").expect("元数据有效");
        assert_eq!(meta.overlays, ["now", "wide"]);
        // 目录名不合法时整个包读不出来。
        // An invalid directory name makes the whole pack unreadable.
        let bad = text.replace("\"old\"", "\"a/b\"");
        assert!(parse(&bad, "file/a").is_none());
    }

    #[test]
    fn overlays_reaching_old_versions_need_the_formats_key_everywhere() {
        let text = r#"{
            "pack": {"description": "x", "min_format": 100, "max_format": 130},
            "overlays": {"entries": [
                {"directory": "old", "formats": [48, 81], "min_format": 48, "max_format": 121},
                {"directory": "now", "min_format": 121, "max_format": 121}
            ]}
        }"#;
        assert!(parse(text, "file/a").is_none());
    }

    #[test]
    fn filters_test_namespace_and_path_independently_with_find_semantics() {
        let text = r#"{
            "pack": {"description": "x", "min_format": 121, "max_format": 121},
            "filter": {"block": [
                {"namespace": "^minecraft$", "path": "function/a"},
                {"namespace": "other"}
            ]}
        }"#;
        let filter = parse(text, "file/a")
            .and_then(|meta| meta.filter)
            .expect("有过滤器");
        assert!(filter.namespace_filtered("minecraft"));
        assert!(filter.namespace_filtered("another"));
        assert!(!filter.namespace_filtered("mine"));
        // 第二条没写路径，所以任何路径都算命中。
        // The second entry has no path, so every path counts as filtered.
        assert!(filter.path_filtered("anything"));
    }

    #[test]
    fn a_broken_filter_is_dropped_without_losing_the_pack() {
        let text = r#"{
            "pack": {"description": "x", "min_format": 121, "max_format": 121},
            "filter": {"block": [{"namespace": "("}]}
        }"#;
        assert!(parse(text, "file/a").expect("包还在").filter.is_none());
    }
}
