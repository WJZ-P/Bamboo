//! 把两份配置文件读成键值，读不懂时说清错在哪。
//!
//! 读不懂的文件一律报错、不拿默认值顶上：启动会把配置写回去，顶上的默认值就把存档名、
//! 白名单开关和代理转发密钥全盖掉了，`forwarding` 回到 `off` 之后离线模式的代理服还能被人
//! 冒名直连。
//!
//! Reads the two settings files into entries and says exactly what is wrong when it cannot.
//! An unreadable file is an error, never a set of defaults: a start writes the settings back,
//! so defaults would overwrite the world name, the whitelist switch and the forwarding secret,
//! and `forwarding = off` lets anyone join an offline-mode proxy backend under any name.

use std::{
    collections::{HashMap, hash_map::Entry},
    fs, io,
    path::Path,
};

use toml::Table;
use tracing::warn;

/// 出错的那一行最多显示这么多个字符。 / How much of the offending line an error shows.
const SHOWN_CHARS: usize = 120;

/// 不进日志的值：键名里带这些字样的。 / Keys whose values stay out of logs.
pub(super) fn is_secret(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    ["secret", "password", "token"]
        .iter()
        .any(|part| key.contains(part))
}

/// 读一份配置文件。不存在时是 `None`；别的失败（没有权限、是个文件夹、链接断了）都报错。
///
/// Read a settings file; `None` when it does not exist. Every other failure (no permission, a
/// folder, a dangling link) is an error.
pub(super) fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error)
            if error.kind() == io::ErrorKind::NotFound && fs::symlink_metadata(path).is_err() =>
        {
            Ok(None)
        }
        Err(error) => Err(io::Error::new(
            error.kind(),
            format!(
                "读不了 {}：{error}。服务器没有启动，文件没有改动。请检查这个文件在不在、\
                 运行服务器的用户有没有读取权限",
                shown(path)
            ),
        )),
    }
}

/// `server.properties` 的文本，照官方 `Settings.loadFromFile`：先按 UTF-8 严格解码，解不开就
/// 整份按 ISO-8859-1 重读。第二项表示走了后一条路。
///
/// 有空字节的是 UTF-16（PowerShell 的 `>`、记事本的「Unicode」）：官方会把每个键都读成认不得
/// 的名字、用默认值盖掉文件，这里报错。
///
/// The text of `server.properties` like vanilla `Settings.loadFromFile`: strict UTF-8 first, and
/// the whole file as ISO-8859-1 when that fails (the second item). NUL bytes mean UTF-16
/// (PowerShell's `>`, Notepad's "Unicode"); vanilla would recognise no key and overwrite the
/// file with defaults, so that is an error here.
pub(super) fn properties_text(path: &Path, bytes: Vec<u8>) -> io::Result<(String, bool)> {
    let (text, latin1) = match String::from_utf8(bytes) {
        Ok(text) => (text, false),
        Err(error) => (
            error.as_bytes().iter().copied().map(char::from).collect(),
            true,
        ),
    };
    match text.find('\0') {
        Some(at) => Err(mistake(
            path,
            &text,
            at,
            "文件里有空字节，多半是存成了 UTF-16（PowerShell 的 > 和记事本的「Unicode」都会这样）",
            "请用记事本打开，另存为 UTF-8 编码再启动",
        )),
        None => Ok((text, latin1)),
    }
}

/// `server.properties` 的键值，按文件顺序；同一个键写了几次的只留最后一次（Java 的
/// `Properties` 是一张表，后写的盖掉先写的）。
///
/// The entries of `server.properties` in file order; of a repeated key only the last one stays,
/// as in Java's `Properties` table.
pub(super) fn properties(path: &Path, bytes: Vec<u8>) -> io::Result<Vec<(String, String)>> {
    let (text, latin1) = properties_text(path, bytes)?;
    let all = java_properties(&text).map_err(|at| {
        mistake(
            path,
            &text,
            at,
            "\\u 后面要跟四位十六进制数",
            "反斜杠本身要写成两个（\\\\），改好这一行再启动",
        )
    })?;
    if latin1 {
        let garbled: Vec<&str> = all
            .iter()
            .filter(|(key, value)| !key.is_ascii() || !value.is_ascii())
            .map(|(key, _)| key.as_str())
            .collect();
        warn!(file = %path.display(), keys = %garbled.join(", "), "server.properties is not UTF-8 and was read as ISO-8859-1 like the official server does: non-English text in these keys is garbled. Save the file as UTF-8 and enter them again");
    }
    let mut kept: Vec<(String, String)> = Vec::with_capacity(all.len());
    let mut positions: HashMap<String, usize> = HashMap::with_capacity(all.len());
    for (key, value) in all {
        match positions.entry(key.clone()) {
            Entry::Vacant(free) => {
                free.insert(kept.len());
                kept.push((key, value));
            }
            Entry::Occupied(at) => {
                let earlier = &mut kept[*at.get()].1;
                if *earlier != value {
                    warn!(file = %path.display(), key, "server.properties sets this key more than once; the last value is used");
                    *earlier = value;
                }
            }
        }
    }
    Ok(kept)
}

/// Java `Properties.load(Reader)`：行首空白、`#` / `!` 注释、行尾反斜杠续行、键和值之间的
/// `=` / `:` / 空白、`\uXXXX` 等转义。`\u` 后面不是四位十六进制时返回那个反斜杠的字节位置
/// （官方抛 `IllegalArgumentException`，服务端起不来）。
///
/// Java `Properties.load(Reader)`: leading white space, `#` / `!` comments, lines continued by a
/// trailing backslash, `=` / `:` / white space between key and value, and escapes such as
/// `\uXXXX`. A malformed `\u` returns the byte offset of its backslash (vanilla throws
/// `IllegalArgumentException` and does not start).
pub(super) fn java_properties(text: &str) -> Result<Vec<(String, String)>, usize> {
    let mut entries = Vec::new();
    let mut chars = text.char_indices().peekable();
    // 接起续行之后的一行，带着每个字符的位置。 / One line after joining, with offsets.
    let mut line: Vec<(usize, char)> = Vec::new();
    loop {
        line.clear();
        let mut skip_blank = true;
        let mut continued = false;
        let mut backslash = false;
        let ended = loop {
            let Some((at, c)) = chars.next() else {
                break true;
            };
            if skip_blank {
                if is_blank(c) || (!continued && matches!(c, '\r' | '\n')) {
                    continue;
                }
                skip_blank = false;
                continued = false;
            }
            if line.is_empty() && matches!(c, '#' | '!') {
                while chars.next_if(|(_, c)| !matches!(c, '\r' | '\n')).is_some() {}
                skip_blank = true;
                continue;
            }
            if !matches!(c, '\r' | '\n') {
                line.push((at, c));
                backslash = c == '\\' && !backslash;
            } else if line.is_empty() {
                skip_blank = true;
            } else if backslash {
                line.pop();
                skip_blank = true;
                continued = true;
                backslash = false;
                if c == '\r' {
                    chars.next_if(|(_, c)| *c == '\n');
                }
            } else {
                break false;
            }
        };
        if ended && backslash {
            line.pop();
        }
        if !line.is_empty() {
            entries.push(split(&line)?);
        }
        if ended {
            return Ok(entries);
        }
    }
}

fn is_blank(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\u{c}')
}

/// 在第一个没转义的 `=`、`:` 或空白处分开键和值。
///
/// Split key and value at the first unescaped `=`, `:` or white space.
fn split(line: &[(usize, char)]) -> Result<(String, String), usize> {
    let mut backslash = false;
    let key_len = line
        .iter()
        .position(|&(_, c)| {
            let ends = !backslash && (matches!(c, '=' | ':') || is_blank(c));
            backslash = c == '\\' && !backslash;
            ends
        })
        .unwrap_or(line.len());
    let mut value = &line[key_len..];
    let mut separated = false;
    while let [(_, c), rest @ ..] = value {
        if matches!(c, '=' | ':') && !separated {
            separated = true;
        } else if !is_blank(*c) {
            break;
        }
        value = rest;
    }
    Ok((unescape(&line[..key_len])?, unescape(value)?))
}

fn unescape(line: &[(usize, char)]) -> Result<String, usize> {
    let mut units: Vec<u16> = Vec::with_capacity(line.len());
    let mut rest = line.iter();
    let push = |units: &mut Vec<u16>, c: char| units.extend(c.encode_utf16(&mut [0; 2]).iter());
    while let Some(&(at, c)) = rest.next() {
        if c != '\\' {
            push(&mut units, c);
            continue;
        }
        match rest.next().map(|&(_, c)| c) {
            Some('u') => {
                let mut unit = 0_u16;
                for _ in 0..4 {
                    let digit = rest.next().and_then(|(_, c)| c.to_digit(16)).ok_or(at)?;
                    unit = unit << 4 | digit as u16;
                }
                units.push(unit);
            }
            Some('t') => units.push(9),
            Some('n') => units.push(10),
            Some('f') => units.push(12),
            Some('r') => units.push(13),
            Some(other) => push(&mut units, other),
            None => {}
        }
    }
    Ok(String::from_utf16_lossy(&units))
}

/// `bamboo.toml` 的文本和表格。 / The text and table of `bamboo.toml`.
pub(super) fn toml(path: &Path, bytes: Vec<u8>) -> io::Result<(String, Table)> {
    const FIX: &str = "改好这一行再启动：文字要加英文双引号，开关写 true 或 false。也可以把这个文件改名\
         留底，启动时会写出一份默认的，再把原来的设置抄回去";
    let text = String::from_utf8(bytes).map_err(|error| {
        // 坏字节之前的一段本来就是 UTF-8，替换字符不会挪动它的位置。
        // Everything before the bad byte is UTF-8, so replacement characters keep its offset.
        let at = error.utf8_error().valid_up_to();
        mistake(
            path,
            &String::from_utf8_lossy(error.as_bytes()),
            at,
            "文件不是 UTF-8 编码",
            "请用记事本打开，另存为 UTF-8 编码再启动",
        )
    })?;
    // 旧版记事本存的 UTF-8 开头有一个标记，不算内容。
    // Older Notepad versions start UTF-8 files with a mark that is not content.
    let text = match text.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_owned(),
        None => text,
    };
    match text.parse::<Table>() {
        Ok(table) => Ok((text, table)),
        Err(error) => {
            let at = error.span().map_or(0, |span| span.start);
            Err(mistake(
                path,
                &text,
                at,
                &format!("写法不对（{}）", error.message().replace('\n', "，")),
                FIX,
            ))
        }
    }
}

/// 某个键的值读得懂、但不能照着启动。指到那个键的值，没写这个键时指到文件开头。
///
/// A value that parses but must not be started with. Points at the value of that key, or at the
/// start of the file when the key is absent.
pub(super) fn bad_value(path: &Path, text: &str, key: &str, reason: &str, fix: &str) -> io::Error {
    let at = toml::de::DeTable::parse(text)
        .ok()
        .and_then(|table| Some(table.get_ref().get(key)?.span().start))
        .unwrap_or(0);
    mistake(path, text, at, reason, fix)
}

/// 文件里有一处读不懂：哪个文件、第几行第几列、那一行写了什么、怎么办。`at` 是字节位置。
///
/// One place in a file cannot be read: which file, line and column, what the line says and what
/// to do. `at` is a byte offset.
fn mistake(path: &Path, text: &str, at: usize, reason: &str, fix: &str) -> io::Error {
    let at = text.floor_char_boundary(at);
    let start = text[..at].rfind('\n').map_or(0, |newline| newline + 1);
    let line = text[start..].lines().next().unwrap_or_default();
    let row = text[..start].matches('\n').count() + 1;
    let column = text[start..at].chars().count() + 1;
    let content: String = if is_secret(line) {
        let key = line.split(['=', ':']).next().unwrap_or_default();
        format!("{}=（密钥不显示）", key.trim_end())
    } else {
        line.chars()
            .filter(|c| !c.is_control())
            .take(SHOWN_CHARS)
            .collect()
    };
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!(
            "{} 第 {row} 行第 {column} 列：{reason}。这一行是「{}」。服务器没有启动，文件没有改动。{fix}",
            shown(path),
            content.trim()
        ),
    )
}

/// 报错里写绝对路径，照着就能打开。 / Errors show the absolute path, ready to open.
pub(super) fn shown(path: &Path) -> String {
    std::path::absolute(path)
        .unwrap_or_else(|_| path.to_owned())
        .display()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(entries: &[(&str, &str)]) -> Vec<(String, String)> {
        entries
            .iter()
            .map(|&(key, value)| (key.to_owned(), value.to_owned()))
            .collect()
    }

    /// 期望值是 JDK 25 `java.util.Properties.load(StringReader)` 跑同样的文本得到的。
    ///
    /// The expected entries are what `java.util.Properties.load(StringReader)` of JDK 25 returns
    /// for the same text.
    #[test]
    fn properties_are_read_like_java() {
        for (text, expected) in [
            (
                "# note\n  ! note\n\n \tmotd = \\u4f60\\u597D hi  \r\nlevel-name:my\\ world\r  level-seed   12 34\nempty\nurl=http\\://a/b\\=c\\\\d\\q\n",
                &[
                    ("motd", "你好 hi  "),
                    ("level-name", "my world"),
                    ("level-seed", "12 34"),
                    ("empty", ""),
                    ("url", "http://a/b=c\\dq"),
                ][..],
            ),
            (
                "motd=one \\\n    two \\\r\n\n \t three\nlevel-seed=a\\\\\nnext=b\\",
                &[
                    ("motd", "one two "),
                    ("three", ""),
                    ("level-seed", "a\\"),
                    ("next", "b"),
                ],
            ),
            (
                "a==b\nc = = d\ne\\=f=g\nh\\\\=i\nj:=k\n",
                &[
                    ("a", "=b"),
                    ("c", "= d"),
                    ("e=f", "g"),
                    ("h\\", "i"),
                    ("j", "=k"),
                ],
            ),
            (
                "a=b\\\n# not a comment\nb=\\\n\n",
                &[("a", "b# not a comment"), ("b", "")],
            ),
            ("k=\\ud83d\\ude00\\t\\f.\n", &[("k", "😀\t\u{c}.")]),
        ] {
            assert_eq!(java_properties(text), Ok(pairs(expected)), "{text:?}");
        }
        assert_eq!(java_properties("ok=1\nx=\\u12g4\n"), Err(7));
    }

    #[test]
    fn the_last_of_a_repeated_key_wins_like_java() {
        let bytes = b"motd=first\nmotd=second\n# tail\\\nx=1\n".to_vec();
        assert_eq!(
            properties(Path::new("server.properties"), bytes).unwrap(),
            pairs(&[("motd", "second"), ("x", "1")])
        );
    }

    #[test]
    fn secrets_never_reach_an_error() {
        for text in [
            "forwarding_secret = \"hunter2\n",
            "forwarding_secret = hunter2\n",
        ] {
            let error = toml(Path::new("bamboo.toml"), text.into())
                .unwrap_err()
                .to_string();
            assert!(!error.contains("hunter2"), "{error}");
            assert!(
                error.contains("第 1 行") && error.contains("forwarding_secret"),
                "{error}"
            );
        }
    }
}
