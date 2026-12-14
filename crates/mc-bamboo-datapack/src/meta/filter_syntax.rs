//! 资源键只含 ASCII。把类的并集、文字转义与属性名转换成同一字符集上的等价模式。
//! Resource keys are ASCII. Translate class unions, quoted literals and named properties
//! to equivalent patterns over that alphabet.

use std::borrow::Cow;

pub(super) fn translate(text: &str) -> Cow<'_, str> {
    if !text.contains(['[', '\\']) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    let mut depth = 0usize;
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                let Some(escape) = chars.next() else {
                    out.push(ch);
                    break;
                };
                let rest = chars.as_str();
                if escape == 'Q' {
                    let (literal, tail) = rest.split_once(r"\E").unwrap_or((rest, ""));
                    out.push_str(&regex::escape(literal));
                    chars = tail.chars();
                    continue;
                }
                if matches!(escape, 'p' | 'P')
                    && let Some((name, tail)) =
                        rest.strip_prefix('{').and_then(|r| r.split_once('}'))
                    && let Some(class) = property(name)
                {
                    out.push('[');
                    if escape == 'P' {
                        out.push('^');
                    }
                    out.push_str(class);
                    out.push(']');
                    chars = tail.chars();
                    continue;
                }
                match escape {
                    'h' => out.push_str(r"[\x09\x20]"),
                    'H' => out.push_str(r"[^\x09\x20]"),
                    'v' => out.push_str(r"[\x0a-\x0d]"),
                    'V' => out.push_str(r"[^\x0a-\x0d]"),
                    _ => {
                        out.push(ch);
                        out.push(escape);
                    }
                }
            }
            '[' => {
                depth += 1;
                out.push(ch);
                // [[:alpha:]] 里第二个 [ 开启嵌套字符类，冒号只是普通字符。
                // In [[:alpha:]] the second [ opens a nested class with literal colons.
                if chars.as_str().starts_with(':') {
                    chars.next();
                    out.push_str(r"\x3a");
                }
            }
            ']' => {
                depth = depth.saturating_sub(1);
                out.push(ch);
            }
            '~' if depth != 0 => out.push_str(r"\x7e"),
            '-' if depth != 0 && chars.as_str().starts_with('-') => {
                // 保留第一个连字符的范围含义，[a--z] 的倒序范围仍然报错。
                // Keep the first range operator so reversed ranges such as [a--z] still fail.
                chars.next();
                out.push_str(r"-\x2d");
            }
            '-' if depth != 0 && chars.as_str().starts_with('[') => out.push_str(r"\x2d"),
            _ => out.push(ch),
        }
    }
    Cow::Owned(out)
}

fn property(name: &str) -> Option<&'static str> {
    Some(match name {
        "Lower" | "javaLowerCase" => "a-z",
        "Upper" | "javaUpperCase" => "A-Z",
        "Alpha" | "javaLetter" | "javaAlphabetic" | "javaUnicodeIdentifierStart" => "A-Za-z",
        "Digit" | "javaDigit" => "0-9",
        "Alnum" | "javaLetterOrDigit" => "A-Za-z0-9",
        "XDigit" => "A-Fa-f0-9",
        "ASCII" => r"\x00-\x7f",
        "Punct" => r"\x21-\x2f\x3a-\x40\x5b-\x60\x7b-\x7e",
        "Graph" => r"\x21-\x7e",
        "Print" => r"\x20-\x7e",
        "Blank" => r"\x09\x20",
        "Cntrl" | "javaISOControl" => r"\x00-\x1f\x7f",
        "Space" | "javaWhitespace" => r"\x09-\x0d\x20",
        "javaSpaceChar" => r"\x20",
        "javaJavaIdentifierStart" => "A-Za-z_$",
        "javaJavaIdentifierPart" => "A-Za-z0-9_$",
        "javaUnicodeIdentifierPart" => "A-Za-z0-9_",
        _ => return None,
    })
}
