//! 创建可供仓库下次发现的目录包。
//! Create a directory pack for the next repository discovery.

use std::{io, io::Write, path::Path};

use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::OpenOptions;
use serde_json::{Value, json};

use crate::{DATA_PACK_FORMAT, directory::Directory, ident, meta};

/// 创建失败的阶段及文件系统错误。
/// The stage of a failed pack creation, including filesystem errors.
#[derive(Debug)]
pub enum CreateError {
    /// 名字不是合法的单段路径。
    /// The name is not a valid path segment.
    InvalidName,
    /// 合法的路径段在某些文件系统上不可移植。
    /// The segment is reserved on some filesystems.
    InvalidFullName,
    /// 目标文件或目录已经存在。
    /// The target file or directory exists.
    AlreadyExists,
    /// 未能打开目录、建目录或写入元数据。
    /// The directory or metadata file could not be opened, created or written.
    Io(io::Error),
}

impl From<io::Error> for CreateError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl CreateError {
    /// 命令反馈使用的翻译键。
    /// Translation key for command feedback.
    pub fn translation_key(&self) -> &'static str {
        match self {
            Self::InvalidName => "commands.datapack.create.invalid_name",
            Self::InvalidFullName => "commands.datapack.create.invalid_full_name",
            Self::AlreadyExists => "commands.datapack.create.already_exists",
            Self::Io(_) => "commands.datapack.create.io_failure",
        }
    }
}

/// 依路径段和可移植性两道检查的顺序校验目录名。
/// Validate the path segment, then its portability.
pub fn validate_name(name: &str) -> Result<(), CreateError> {
    if name.is_empty() || name == "." || !ident::valid_namespace(name) {
        return Err(CreateError::InvalidName);
    }
    let stem = name.split('.').next().unwrap_or_default();
    let reserved = matches!(stem, "com" | "con" | "prn" | "aux" | "nul")
        || matches!(
            stem.as_bytes(),
            [b'c', b'o', b'm', b'1'..=b'9'] | [b'l', b'p', b't', b'1'..=b'9']
        );
    if name.ends_with('.') || reserved {
        return Err(CreateError::InvalidFullName);
    }
    Ok(())
}

pub(crate) fn write(
    folder: Option<&Path>,
    name: &str,
    description: &Value,
) -> Result<(), CreateError> {
    validate_name(name)?;
    let path = folder.ok_or_else(|| io::Error::other("world has no datapacks directory"))?;
    let root = Directory::existing_folder(path)?;
    if root.0.metadata(name).is_ok() {
        return Err(CreateError::AlreadyExists);
    }
    let current = DATA_PACK_FORMAT;
    let min = if current.minor == 0 {
        json!(current.major)
    } else {
        json!([current.major, current.minor])
    };
    let metadata = json!({"pack": {"description": description, "min_format": min, "max_format": current.major}});
    let mut text =
        serde_json::to_string_pretty(&metadata).map_err(|e| CreateError::Io(e.into()))?;
    // 元数据写入器在字符串内转义这两个行分隔符。
    // The metadata writer escapes these two line separators inside strings.
    if text.contains(['\u{2028}', '\u{2029}']) {
        text = text
            .replace('\u{2028}', "\\u2028")
            .replace('\u{2029}', "\\u2029");
    }

    root.0.create_dir(name)?;
    let pack = root.child(name)?;
    pack.0.create_dir("data")?;
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        .follow(FollowSymlinks::No);
    let mut file = pack.0.open_with(meta::FILE_NAME, &options)?;
    file.write_all(text.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PackConfig, Repository, repository::tests::Scratch};

    #[test]
    fn path_segment_errors_precede_portability_errors() {
        for name in [
            "", ".", "..", "A", "UPPER.", "a/b", "a\\b", "a b", "clock$", "a:b",
        ] {
            assert!(
                matches!(validate_name(name), Err(CreateError::InvalidName)),
                "{name:?}"
            );
        }
        for name in [
            "ends.", "com", "com9.txt", "lpt1.ext", "con", "nul.txt", "aux", "prn",
        ] {
            assert!(
                matches!(validate_name(name), Err(CreateError::InvalidFullName)),
                "{name:?}"
            );
        }
        for name in ["com0", "lpt", "com10", ".hidden", "a..b", "pair.zip"] {
            validate_name(name).unwrap();
        }
    }

    #[test]
    fn new_directory_is_discovered_then_selected() {
        let scratch = Scratch::new("create");
        let mut repo = Repository::new(Some(scratch.0.clone()));
        repo.configure(&PackConfig::default());
        repo.create_pack("pair", &json!("Test")).unwrap();
        assert!(scratch.0.join("pair/data").is_dir());
        let file = scratch.0.join("pair/pack.mcmeta");
        let expected = "{\n  \"pack\": {\n    \"description\": \"Test\",\n    \"min_format\": 121,\n    \"max_format\": 121\n  }\n}";
        assert!(matches!(
            repo.create_pack("pair", &json!("different")),
            Err(CreateError::AlreadyExists)
        ));
        assert_eq!(std::fs::read_to_string(file).unwrap(), expected);
        assert!(repo.pack("file/pair").is_none());
        let (selection, _) = repo.discover_new(&[]);
        assert_eq!(repo.selected(), &["vanilla"]);
        assert_eq!(selection, ["vanilla", "file/pair"]);
        assert_eq!(
            repo.pack("file/pair").unwrap().meta.description,
            json!("Test")
        );
        repo.set_selected(&selection);
        assert!(repo.is_selected("file/pair"));
    }

    #[test]
    fn a_completed_discovery_preserves_commands_that_followed_its_scan() {
        let scratch = Scratch::new("create-scan");
        let mut repo = Repository::new(Some(scratch.0.clone()));
        repo.reload();
        repo.create_pack("before", &json!("Before")).unwrap();
        let mut scanned = repo.clone();
        let boundary = scanned.creation_count();
        scanned.reload();
        repo.create_pack("listed", &json!("Listed")).unwrap();
        repo.list_created();
        repo.create_pack("hidden", &json!("Hidden")).unwrap();
        repo.accept_scan(scanned, boundary);
        assert!(repo.pack("file/before").is_some());
        assert!(repo.pack("file/listed").is_some());
        assert!(repo.pack("file/hidden").is_none());
        repo.list_created();
        assert!(repo.pack("file/hidden").is_some());
    }

    #[test]
    fn a_missing_pack_directory_is_an_io_failure() {
        let scratch = Scratch::new("create-parent");
        let mut repo = Repository::new(Some(scratch.0.join("gone")));
        assert!(matches!(
            repo.create_pack("pair", &json!("Test")),
            Err(CreateError::Io(_))
        ));
        assert!(!scratch.0.join("gone").exists());
    }
}
