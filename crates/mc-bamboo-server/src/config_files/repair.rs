//! 配置文件写坏、开不了服时的出路：坏的那份改名留底，再按默认设置写一份新的。好的那份不动。
//!
//! The way out when a settings file is damaged and the server cannot start: the damaged file is
//! kept under another name and a new one is written with defaults. The healthy file stays.

use std::{fs, io, path::Path};

use super::{BAMBOO_FILE, PROPERTIES_FILE, load_or_create, read_bamboo, read_official};

/// 内容读不懂的配置文件的名字；空的表示两份都读得懂（或者还没有）。没权限、是个文件夹这类
/// 问题不算写坏，改名也没用，直接报错。
///
/// The settings files whose content cannot be read; empty when both are fine or absent. A
/// missing permission or a folder in the way is not damage and renaming would not help, so
/// those are errors.
pub fn damaged(directory: &Path) -> io::Result<Vec<&'static str>> {
    let mut names = Vec::new();
    for (name, problem) in [
        (
            PROPERTIES_FILE,
            read_official(&directory.join(PROPERTIES_FILE)).err(),
        ),
        (BAMBOO_FILE, read_bamboo(&directory.join(BAMBOO_FILE)).err()),
    ] {
        match problem {
            None => {}
            Some(error) if error.kind() == io::ErrorKind::InvalidData => names.push(name),
            Some(error) => return Err(error),
        }
    }
    Ok(names)
}

/// 把写坏的那几份改名成 `<文件名>.broken`（有了就 `.broken-2`、`.broken-3`），再写出默认的。
/// 返回留底的文件名。
///
/// Rename the damaged files to `<name>.broken` (then `.broken-2`, `.broken-3`) and write
/// defaults in their place. Returns the names they are kept under.
pub fn reset_damaged(directory: &Path) -> io::Result<Vec<String>> {
    let mut kept = Vec::new();
    for name in damaged(directory)? {
        let copy = (1..)
            .map(|number| match number {
                1 => format!("{name}.broken"),
                _ => format!("{name}.broken-{number}"),
            })
            .find(|copy| fs::symlink_metadata(directory.join(copy)).is_err())
            .expect("the names never run out");
        fs::rename(directory.join(name), directory.join(&copy)).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("没能给 {name} 改名留底：{error}。文件没有改动，请先关掉正在编辑它的程序"),
            )
        })?;
        kept.push(copy);
    }
    if kept.is_empty() {
        return Err(io::Error::other(
            "两份配置文件现在都读得懂，不用重新生成。点「重新读取」就行",
        ));
    }
    load_or_create(directory, true).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "坏掉的文件已经留底成 {}，但没能写出新的：{error}",
                kept.join("、")
            ),
        )
    })?;
    Ok(kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 只换坏的那份，好的那份里的设置还在；坏文件一个字节不差地留着，第二次也不盖掉第一次的。
    ///
    /// Only the damaged file is replaced and the healthy one keeps its settings; every damaged
    /// file survives byte for byte, also the second time.
    #[test]
    fn a_damaged_file_is_kept_and_only_that_one_starts_over() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(PROPERTIES_FILE), "level-name=survival\n").unwrap();
        let bamboo = dir.path().join(BAMBOO_FILE);
        for (text, copy) in [
            (
                "forwarding = \"modern\"\nforwarding_secret = \"abc\n",
                "bamboo.toml.broken",
            ),
            ("forwarding = modern\n", "bamboo.toml.broken-2"),
        ] {
            fs::write(&bamboo, text).unwrap();
            assert_eq!(damaged(dir.path()).unwrap(), [BAMBOO_FILE]);
            assert_eq!(reset_damaged(dir.path()).unwrap(), [copy]);
            assert_eq!(fs::read_to_string(dir.path().join(copy)).unwrap(), text);
            assert!(damaged(dir.path()).unwrap().is_empty());
        }
        let files = super::super::read(dir.path()).unwrap();
        assert_eq!(files.official.level_name, "survival");
    }

    /// 没坏的不动；不是写坏的问题报错，不改名。
    ///
    /// Healthy files are left alone, and a problem that is not damage is an error without a
    /// rename.
    #[test]
    fn nothing_is_renamed_without_damage() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(PROPERTIES_FILE), "motd=hi\n").unwrap();
        assert!(reset_damaged(dir.path()).is_err());
        assert_eq!(
            fs::read(dir.path().join(PROPERTIES_FILE)).unwrap(),
            b"motd=hi\n"
        );
        assert!(!dir.path().join(BAMBOO_FILE).exists());

        fs::create_dir(dir.path().join(BAMBOO_FILE)).unwrap();
        fs::write(dir.path().join(PROPERTIES_FILE), "a\0b").unwrap();
        assert!(reset_damaged(dir.path()).is_err());
        assert_eq!(fs::read(dir.path().join(PROPERTIES_FILE)).unwrap(), b"a\0b");
    }
}
