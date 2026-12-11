//! 行为准则：官方 `DedicatedServer.readCodeOfConducts` 读 `codeofconduct/` 目录，
//! `ServerConfigurationPacketListenerImpl.addOptionalTasks` 按玩家的语言挑一份在配置阶段发出。
//!
//! The code of conduct: vanilla `DedicatedServer.readCodeOfConducts` reads the
//! `codeofconduct/` folder, and `ServerConfigurationPacketListenerImpl.addOptionalTasks` picks
//! one by the player's language during configuration.

use std::{
    io,
    path::{Path, PathBuf},
};

/// 读不了行为准则目录：官方这时在 `DedicatedServer` 的构造函数里抛异常，服务端起不来。
///
/// The code of conduct folder cannot be read: vanilla throws from the `DedicatedServer`
/// constructor then and the server does not start.
#[derive(Debug, thiserror::Error)]
pub enum CodeOfConductError {
    /// 目录不存在，或者不是目录（不跟随符号链接）。
    ///
    /// The folder is missing or not a directory (symbolic links are not followed).
    #[error("Code of Conduct folder does not exist: {0}")]
    MissingFolder(String),
    /// 一份准则文件链到了目录外面。
    ///
    /// A code of conduct file links outside the folder.
    #[error(
        "Failed to read Code of Conduct file \"{0}\" because it links to a file outside the allowed directory"
    )]
    OutsideFolder(String),
    /// 一份准则文件读不出来（包括不是 UTF-8）。
    ///
    /// A code of conduct file cannot be read (including invalid UTF-8).
    #[error("Failed to read Code of Conduct file {path}")]
    File {
        /// 文件路径。 / The file path.
        path: String,
        /// 原因。 / The cause.
        #[source]
        source: io::Error,
    },
    /// 列目录或解析路径失败。
    ///
    /// Listing the folder or resolving a path failed.
    #[error("Failed to read Code of Conduct folder")]
    Folder(#[source] io::Error),
    /// 两个文件名小写后是同一种语言（Guava `ImmutableMap.Builder.build`）。
    ///
    /// Two file names are the same language once lowercased (Guava
    /// `ImmutableMap.Builder.build`).
    #[error("Multiple entries with same key: {key}={first} and {key}={second}")]
    Duplicate {
        /// 语言。 / The language.
        key: String,
        /// 先读到的文本。 / The text read first.
        first: String,
        /// 后读到的文本。 / The text read second.
        second: String,
    },
}

/// 各语言的行为准则，按读目录的顺序。空的时候配置阶段不发。
///
/// The code of conduct per language, in folder order. Empty means configuration sends none.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct CodeOfConducts {
    texts: Vec<(String, String)>,
}

impl CodeOfConducts {
    /// 官方 `readCodeOfConducts`：`dir` 下以 `.txt` 结尾的文件，去掉扩展名再小写是语言；
    /// 文件真实路径的上级目录必须就是 `dir` 的绝对路径；内容按行读出用 `\n` 接起来，再去掉
    /// `§` 格式代码。目录项按文件名排序（官方是 `Files.list` 的顺序，平台决定）。
    ///
    /// Vanilla `readCodeOfConducts`: files under `dir` ending in `.txt`, the language being
    /// the stem lowercased; a file's real parent must be the absolute `dir`; the content is
    /// read as lines joined with `\n`, then `§` format codes are stripped. Entries are sorted
    /// by file name (vanilla uses the platform's `Files.list` order).
    pub(crate) fn read(dir: &Path) -> Result<Self, CodeOfConductError> {
        let is_dir = std::fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir());
        if !is_dir {
            return Err(CodeOfConductError::MissingFolder(dir.display().to_string()));
        }
        let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
            .and_then(|entries| {
                entries
                    .map(|entry| entry.map(|entry| entry.path()))
                    .collect()
            })
            .map_err(CodeOfConductError::Folder)?;
        paths.sort();
        let folder = std::path::absolute(dir).map_err(CodeOfConductError::Folder)?;
        let mut texts: Vec<(String, String)> = Vec::new();
        for path in paths {
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let Some(stem) = name.strip_suffix(".txt") else {
                continue;
            };
            let language = stem.to_lowercase();
            let real = std::fs::canonicalize(&path).map_err(CodeOfConductError::Folder)?;
            if real.parent() != Some(folder.as_path()) {
                return Err(CodeOfConductError::OutsideFolder(
                    path.display().to_string(),
                ));
            }
            let text = std::fs::read_to_string(&path)
                .map(|content| strip_color(&join_lines(&content)))
                .map_err(|source| CodeOfConductError::File {
                    path: path.display().to_string(),
                    source,
                })?;
            if let Some((_, first)) = texts.iter().find(|(key, _)| *key == language) {
                return Err(CodeOfConductError::Duplicate {
                    key: language,
                    first: first.clone(),
                    second: text,
                });
            }
            texts.push((language, text));
        }
        Ok(Self { texts })
    }

    /// 官方 `addOptionalTasks` 里的挑选：玩家语言小写后的那份，没有就 `en_us`，再没有就第一份。
    ///
    /// The pick in vanilla `addOptionalTasks`: the player's language lowercased, else
    /// `en_us`, else the first one.
    pub(crate) fn text_for(&self, language: &str) -> Option<&str> {
        let wanted = language.to_lowercase();
        let find = |key: &str| {
            self.texts
                .iter()
                .find(|(language, _)| language == key)
                .map(|(_, text)| text.as_str())
        };
        find(&wanted)
            .or_else(|| find("en_us"))
            .or_else(|| self.texts.first().map(|(_, text)| text.as_str()))
    }
}

/// `Files.readAllLines` 再 `String.join("\n", …)`：`\r\n`、`\r`、`\n` 都是换行，最后一个换行
/// 后面没有内容时不算一行。
///
/// `Files.readAllLines` then `String.join("\n", …)`: `\r\n`, `\r` and `\n` all end a line,
/// and nothing after the final line break is not a line.
fn join_lines(content: &str) -> String {
    let normalized = content.replace("\r\n", "\n").replace('\r', "\n");
    normalized
        .strip_suffix('\n')
        .unwrap_or(&normalized)
        .to_owned()
}

/// 官方 `StringUtil.stripColor`：去掉 `(?i)§[0-9A-FK-OR]`。
///
/// Vanilla `StringUtil.stripColor`: remove `(?i)§[0-9A-FK-OR]`.
fn strip_color(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '§'
            && chars.peek().is_some_and(
                |next| matches!(next.to_ascii_lowercase(), '0'..='9' | 'a'..='f' | 'k'..='o' | 'r'),
            )
        {
            chars.next();
            continue;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试目录：放在系统临时目录的真实路径下，避免 macOS 的 `/var` 符号链接让上级目录比较
    /// 失败。
    ///
    /// A test folder under the real temporary directory, so macOS's `/var` symbolic link does
    /// not break the parent comparison.
    fn folder(name: &str) -> PathBuf {
        let base = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let dir = base.join(format!(
            "bamboo-code-of-conduct-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("codeofconduct")).unwrap();
        dir.join("codeofconduct")
    }

    #[test]
    fn texts_are_read_per_language_with_lines_joined_and_colors_stripped() {
        let dir = folder("read");
        std::fs::write(dir.join("EN_US.txt"), "§cBe §Lnice§z\r\nline two\n").unwrap();
        std::fs::write(dir.join("de_de.txt"), "Sei nett\rzwei\n\n").unwrap();
        std::fs::write(dir.join("notes.md"), "ignored").unwrap();
        let texts = CodeOfConducts::read(&dir).unwrap();
        assert_eq!(texts.text_for("en_US"), Some("Be nice§z\nline two"));
        assert_eq!(texts.text_for("de_de"), Some("Sei nett\nzwei\n"));
        // 没有这种语言时回到 `en_us`。 / An unknown language falls back to `en_us`.
        assert_eq!(texts.text_for("fr_fr"), Some("Be nice§z\nline two"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn without_en_us_the_first_text_is_used() {
        let dir = folder("first");
        std::fs::write(dir.join("ja_jp.txt"), "b").unwrap();
        std::fs::write(dir.join("de_de.txt"), "a").unwrap();
        let texts = CodeOfConducts::read(&dir).unwrap();
        assert_eq!(texts.text_for("fr_fr"), Some("a"));
        assert_eq!(CodeOfConducts::default().text_for("en_us"), None);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn a_missing_folder_bad_utf8_and_duplicates_stop_the_start() {
        let dir = folder("errors");
        let missing = dir.join("nope");
        assert_eq!(
            CodeOfConducts::read(&missing).unwrap_err().to_string(),
            format!(
                "Code of Conduct folder does not exist: {}",
                missing.display()
            )
        );
        std::fs::write(dir.join("en_us.txt"), [0xff, 0xfe]).unwrap();
        assert_eq!(
            CodeOfConducts::read(&dir).unwrap_err().to_string(),
            format!(
                "Failed to read Code of Conduct file {}",
                dir.join("en_us.txt").display()
            )
        );
        std::fs::write(dir.join("en_us.txt"), "a").unwrap();
        std::fs::write(dir.join("EN_us.txt"), "b").unwrap();
        // 不分大小写的文件系统上这是同一个文件，只有一项。
        // On a case-insensitive file system this is one file and one entry.
        if std::fs::read_dir(&dir).unwrap().count() == 2 {
            assert_eq!(
                CodeOfConducts::read(&dir).unwrap_err().to_string(),
                "Multiple entries with same key: en_us=b and en_us=a"
            );
        }
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn files_linking_outside_the_folder_are_refused() {
        let dir = folder("link");
        let outside = dir.parent().unwrap().join("outside.txt");
        std::fs::write(&outside, "x").unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("en_us.txt")).unwrap();
        assert_eq!(
            CodeOfConducts::read(&dir).unwrap_err().to_string(),
            format!(
                "Failed to read Code of Conduct file \"{}\" because it links to a file outside the allowed directory",
                dir.join("en_us.txt").display()
            )
        );
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}
