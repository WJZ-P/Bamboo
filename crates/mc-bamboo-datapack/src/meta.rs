//! `pack.mcmeta`：`pack`、`features`、`overlays`、`filter` 四段。
//!
//! `pack.mcmeta`: the `pack`, `features`, `overlays` and `filter` sections.

mod filter_syntax;

use regex::bytes::{Regex, RegexBuilder};
use regex_syntax::ast::{self, Ast, Visitor};
use serde_json::{Map, Value};
use tracing::warn;

use crate::format::{Compatibility, DATA_PACK_FORMAT, Intermediary, LAST_PRE_MINOR, PackFormat};

/// 元数据文件名。
///
/// The metadata file name.
pub const FILE_NAME: &str = "pack.mcmeta";

/// 官方 `ResourceFilterSection`：一组 `{namespace?, path?}` 正则。
///
/// 普通表达式按字节查找，环视、反向引用和占有量词使用有界回溯。
///
/// Resource filters use find semantics. Look-around, backreferences and possessive quantifiers
/// need bounded backtracking.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    blocks: Vec<(Option<Pattern>, Option<Pattern>)>,
}

#[derive(Debug, Clone)]
enum Pattern {
    Regular(Regex),
    Extended(Box<fancy_regex::Regex>),
}

impl Pattern {
    fn compile(text: &str) -> Result<Self, String> {
        use ast::ErrorKind;
        let source = text;
        let translated = filter_syntax::translate(source, false)?;
        let text = translated.as_ref();
        let error = match compile_pattern(text) {
            Ok(regex) => return Ok(Self::Regular(regex)),
            Err(error) => error,
        };
        match ast::parse::Parser::new().parse(text) {
            Ok(tree) => {
                if ast::visit(&tree, FilterDialect::default()) != Err(POSSESSIVE) {
                    return Err(error);
                }
            }
            Err(parse) => match parse.kind() {
                ErrorKind::UnsupportedBackreference | ErrorKind::UnsupportedLookAround => {}
                ErrorKind::EscapeUnrecognized if text.contains(r"\k<") => {}
                ErrorKind::FlagUnrecognized if text.contains("(?>") => {}
                _ => return Err(error),
            },
        }
        let extended = filter_syntax::translate(source, true)?;
        let regex = fancy_regex::Regex::new(&extended).map_err(|error| error.to_string())?;
        Ok(Self::Extended(Box::new(regex)))
    }

    fn matches(&self, value: &str) -> bool {
        match self {
            Self::Regular(regex) => regex.is_match(value.as_bytes()),
            Self::Extended(regex) => regex.is_match(value).unwrap_or_else(|error| {
                warn!(%error, "pack filter match failed");
                false
            }),
        }
    }
}

const POSSESSIVE: &str = "possessive quantifier requires atomic repetition";

/// 拒绝两种方言都能编译、含义却不同的写法。
/// Reject constructs that compile with different meanings in the two dialects.
#[derive(Default)]
struct FilterDialect {
    ascii_case: bool,
    possessive: bool,
}

impl Visitor for FilterDialect {
    type Output = bool;
    type Err = &'static str;

    fn finish(self) -> Result<bool, Self::Err> {
        if self.possessive {
            return Err(POSSESSIVE);
        }
        Ok(self.ascii_case)
    }

    fn visit_pre(&mut self, node: &Ast) -> Result<(), Self::Err> {
        if let Ast::Repetition(rep) = node
            && let Ast::Repetition(inner) = &*rep.ast
        {
            // 量词后面只能再跟一个 `+`，而且前一个量词不能已经带 `?` 或 `+` 后缀。
            // A quantifier takes one more `+` at most, and only when it has no `?` or `+` suffix yet.
            if !matches!(rep.op.kind, ast::RepetitionKind::OneOrMore)
                || !rep.greedy
                || !inner.greedy
                || matches!(*inner.ast, Ast::Repetition(_))
            {
                return Err("invalid nested quantifier");
            }
            self.possessive = true;
        }
        let flags = match node {
            Ast::Group(group) => group.flags(),
            Ast::Flags(set) => Some(&set.flags),
            _ => None,
        };
        self.ascii_case |=
            flags.is_some_and(|flags| flags.flag_state(ast::Flag::CaseInsensitive) == Some(true));
        if flags.is_some_and(|flags| {
            flags.items.iter().any(|item| {
                matches!(
                    item.kind,
                    ast::FlagsItemKind::Flag(ast::Flag::Unicode | ast::Flag::SwapGreed)
                )
            })
        }) {
            return Err("Unicode mode flags are unsupported");
        }
        Ok(())
    }

    fn visit_class_set_item_pre(&mut self, item: &ast::ClassSetItem) -> Result<(), Self::Err> {
        if matches!(item, ast::ClassSetItem::Ascii(_)) {
            return Err("POSIX bracket classes have different meanings");
        }
        Ok(())
    }

    fn visit_class_set_binary_op_pre(
        &mut self,
        op: &ast::ClassSetBinaryOp,
    ) -> Result<(), Self::Err> {
        if op.kind != ast::ClassSetBinaryOpKind::Intersection {
            return Err("unsupported character class operator");
        }
        Ok(())
    }
}

fn compile_pattern(text: &str) -> Result<Regex, String> {
    let ast = ast::parse::Parser::new()
        .parse(text)
        .map_err(|error| error.to_string())?;
    let ascii_case =
        ast::visit(&ast, FilterDialect::default()).map_err(|error| format!("'{text}': {error}"))?;
    RegexBuilder::new(text)
        .unicode(!ascii_case)
        .build()
        .map_err(|error| error.to_string())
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
                .is_none_or(|regex| regex.matches(namespace))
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
            .any(|(_, pattern)| pattern.as_ref().is_none_or(|regex| regex.matches(path)))
    }

    fn read(section: &Value) -> Result<Self, String> {
        let entries = section
            .get("block")
            .and_then(Value::as_array)
            .ok_or("No key block")?;
        let pattern = |entry: &Value, key: &str| match entry.get(key) {
            None => Ok(None),
            Some(Value::String(text)) => Pattern::compile(text)
                .map(Some)
                .map_err(|error| format!("Invalid regex pattern '{text}': {error}")),
            Some(other) => Err(format!("Not a string: {other}")),
        };
        let blocks = entries
            .iter()
            .map(|entry| {
                if !entry.is_object() {
                    return Err(format!("filter entry is not an object: {entry}"));
                }
                Ok((pattern(entry, "namespace")?, pattern(entry, "path")?))
            })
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
    pub(crate) filter_error: Option<String>,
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
    match sections(&root, pack) {
        Ok(meta) => Some(meta),
        Err(error) => {
            warn!("Failed to read pack {id} metadata: {error}");
            None
        }
    }
}

fn sections(root: &Map<String, Value>, pack: &Value) -> Result<PackMeta, String> {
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
    let (filter, filter_error) = match root.get("filter").map(Filter::read).transpose() {
        Ok(filter) => (filter, None),
        Err(error) => (None, Some(error)),
    };
    Ok(PackMeta {
        description,
        compatibility,
        features: features.unwrap_or_default(),
        overlays: overlays.unwrap_or_default(),
        filter,
        filter_error,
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
    !matches!(name, "" | "." | "..")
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
    fn extended_filters_find_lookaround_and_backreferences() {
        for (text, yes, no) in [
            ("(?=foo)", "somefoo", "somefo"),
            (r"(foo)\1", "foofoo", "foobar"),
            (r"(?<key>[a-z]+)/\k<key>$", "a/b/b", "a/b/c"),
            ("(?<!keep/)foo(?!bar)", "data/foo", "keep/foo"),
            ("(?<=a/)foo(?=bar)", "a/foobar", "a/foo"),
        ] {
            let pattern = Pattern::compile(text).unwrap();
            assert!(pattern.matches(yes), "{text}");
            assert!(!pattern.matches(no), "{text}");
        }
        assert!(Pattern::compile("(?=broken").is_err());
    }

    #[test]
    fn possessive_filters_never_give_characters_back() {
        for (text, input, found) in [
            ("^a++a$", "aaa", false),
            ("^a*+a$", "a", false),
            ("^a?+a$", "a", false),
            ("^a?+a$", "aa", true),
            ("^a{2,4}+a$", "aaa", false),
            ("^a{2,4}+a$", "aaaaa", true),
            ("^(?:a|ab)++b$", "abb", false),
            ("^(?:a|ab)++b$", "ab", true),
            (r"^a\++a$", "a++a", true),
        ] {
            assert_eq!(
                Pattern::compile(text).unwrap().matches(input),
                found,
                "{text}"
            );
        }
    }

    #[test]
    fn filters_use_nested_class_union_and_identifier_properties() {
        for (text, yes, no) in [
            ("^[[:alpha:]]$", "p", "b"),
            ("^[a~~c]$", "a", "b"),
            ("^[a-z--[b]]$", "b", "3"),
            ("^[a-z&&[^d-f]]$", "b", "d"),
            ("^[a-z&&[a-c]x]$", "x", "f"),
            (r"^\p{javaLowerCase}++$", "abc", "3"),
            (r"^[\p{Alpha}&&[^b]]$", "a", "b"),
            (r"^\p{XDigit}++$", "fa", "g"),
            (r"^\Qtest.file\E$", "test.file", "testxfile"),
            (r"^\H++$", "key/1", "key 1"),
        ] {
            let pattern = Pattern::compile(text).unwrap();
            assert!(pattern.matches(yes), "{text}");
            assert!(!pattern.matches(no), "{text}");
        }
        assert!(Pattern::compile("[a--z]").is_err());
    }

    #[test]
    fn filters_follow_the_official_class_and_escape_grammar() {
        for (text, input, found) in [
            (r"^[\d-a]$", "-", true),
            (r"^[\d-a]$", "b", false),
            ("^[--a]$", "0", true),
            ("^[--a]$", "b", false),
            (r"^[\w-.]$", ".", true),
            (r"^[\v-a]$", "0", true),
            (r"^[\0141\e]$", "a", true),
            (r"^[\0141\e]$", "b", false),
            (r"^\0141\cA?$", "a", true),
            (r"^[\Qa\E-c]$", "b", true),
            (r"^[\Qa\E-c]$", "d", false),
            (r"^[\p{Lower}-]x$", "-x", true),
            (r"^[^\P{Lower}]$", "a", true),
            ("^[a-z&&[def]g]$", "g", true),
            ("^[a-z&&[def]g]$", "a", false),
            ("^(?i)[A-C&&[^B]]$", "b", false),
            ("^(?i)[A-C&&[^B]]$", "c", true),
            (r"^a\>$", "a", false),
            (r"^a\<*b$", "ab", true),
            (r"^a\Z", "a", true),
            (r"\Gb", "ab", false),
            (r"\Ga", "ab", true),
            (r"^a\b{g}b\R?\X$", "abc", true),
            (r"^(?d)a(?u:b)(?U)\w$", "abc", true),
            (r"^\p{LD}\p{InBasicLatin}\p{javaDefined}$", "a-b", true),
            (r"^\p{LD}\p{InBasicLatin}\p{javaDefined}$", "-ab", false),
            (r"^\p{blk=basic latin}$", "a", true),
            (r"^\p{javaTitleCase}?a$", "a", true),
            (r"\p{javaTitleCase}", "a", false),
        ] {
            assert_eq!(
                Pattern::compile(text).unwrap().matches(input),
                found,
                "{text} on {input}"
            );
        }
        // 官方同样拒绝这些写法。
        // The official parser rejects these as well.
        for text in [
            "a*?+",
            "a+?+",
            "a+++",
            "(?P<n>a)",
            r"\u{61}",
            r"\U00000061",
            r"\b{start}a",
            "a(?d)?",
            "(?R)a",
            r"[a-\d]",
        ] {
            assert!(Pattern::compile(text).is_err(), "{text}");
        }
        // 官方接受这几种交集写法，操作数的结合方式在这里写不出来，所以拒绝而不是算错。
        // The official parser accepts these intersections. Their operand grouping cannot be
        // expressed here, so they are rejected instead of being evaluated differently.
        for text in ["[&&a]", "[a&&]", "[a-z&&[b]c&&d]"] {
            assert!(Pattern::compile(text).is_err(), "{text}");
        }
    }

    #[test]
    fn possessive_groups_keep_each_finished_round() {
        for (text, input, found) in [
            ("^(?:a|ab){2}+$", "abab", false),
            ("^(?:a|ab){2}+$", "aa", true),
            ("^(?:a|ab){2}$", "abab", true),
            ("^(a|ab){2,}+b$", "abab", false),
        ] {
            assert_eq!(
                Pattern::compile(text).unwrap().matches(input),
                found,
                "{text} on {input}"
            );
        }
    }

    #[test]
    fn filters_reject_different_dialects_before_matching_identifiers() {
        assert!(!compile_pattern(r"(?i:\u212a)").unwrap().is_match(b"k"));
        for text in [
            "(?=foo)",
            r"(foo)\1",
            "a++a",
            "[a~~c]",
            "[[:alpha:]]",
            "(?U)foo",
        ] {
            assert!(compile_pattern(text).is_err(), "{text}");
        }
        assert!(
            compile_pattern("^(recipe|advancement)/[a-z0-9_.-]+$")
                .unwrap()
                .is_match(b"recipe/stick")
        );
    }

    #[test]
    fn a_broken_filter_keeps_its_diagnostic_until_the_pack_is_opened() {
        let text = r#"{
            "pack": {"description": "x", "min_format": 121, "max_format": 121},
            "filter": {"block": [{"namespace": "("}]}
        }"#;
        let meta = parse(text, "file/a").expect("包还在");
        assert!(meta.filter.is_none());
        assert!(meta.filter_error.is_some());
    }
}
