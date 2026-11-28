//! 官方 `Identifier` 的字符规则。
//!
//! The character rules of official `Identifier`.

/// 缺省命名空间。
///
/// The default namespace.
pub const DEFAULT_NAMESPACE: &str = "minecraft";

/// 官方 `Identifier.isValidNamespace`：`[a-z0-9_.-]`，并且不是 `..`。
///
/// Official `Identifier.isValidNamespace`: `[a-z0-9_.-]` and not `..`.
pub fn valid_namespace(namespace: &str) -> bool {
    namespace != ".."
        && namespace
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-'))
}

/// 官方 `Identifier.isValidPath`：`[a-z0-9/._-]`。
///
/// Official `Identifier.isValidPath`: `[a-z0-9/._-]`.
pub fn valid_path(path: &str) -> bool {
    path.bytes()
        .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'/'))
}

/// 官方 `Identifier.tryParse`：没有冒号或者冒号在最前面时命名空间是 `minecraft`。
/// 返回规范的 `namespace:path`。
///
/// Official `Identifier.tryParse`: the namespace is `minecraft` when there is no colon
/// or the colon comes first. Returns the canonical `namespace:path`.
pub fn parse(text: &str) -> Option<String> {
    let (namespace, path) = match text.split_once(':') {
        Some(("", path)) => (DEFAULT_NAMESPACE, path),
        Some((namespace, path)) => (namespace, path),
        None => (DEFAULT_NAMESPACE, text),
    };
    (valid_namespace(namespace) && valid_path(path)).then(|| format!("{namespace}:{path}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_follows_the_official_separator_rules() {
        assert_eq!(parse("foo").as_deref(), Some("minecraft:foo"));
        assert_eq!(parse(":foo/bar").as_deref(), Some("minecraft:foo/bar"));
        assert_eq!(parse("a.b-c:d_e/f.g").as_deref(), Some("a.b-c:d_e/f.g"));
        assert_eq!(parse("A:b"), None);
        assert_eq!(parse("a:B"), None);
        assert_eq!(parse("..:b"), None);
        assert_eq!(parse("a:b:c"), None);
        assert_eq!(parse("a/b:c"), None);
    }
}
