//! Portable bundles keep their server data next to the entry point. Installed
//! binaries without the marker retain their normal working-directory default.
use std::{
    env, fs, io,
    path::{Component, Path, PathBuf},
};

pub const MARKER: &str = "bamboo.portable";
pub const PLUGIN_LOCATION: &str = "desktop-plugins.json";

pub fn marked(root: &Path) -> io::Result<bool> {
    match fs::metadata(root.join(MARKER)) {
        Ok(m) if m.is_file() => Ok(true),
        Ok(_) => Err(io::Error::other("bamboo.portable must be a file")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn locate(exe: &Path) -> io::Result<Option<PathBuf>> {
    let dir = exe
        .parent()
        .ok_or_else(|| io::Error::other("Missing executable directory"))?;
    if marked(dir)? {
        return Ok(Some(dir.to_owned()));
    }
    if dir
        .file_name()
        .is_some_and(|s| s.eq_ignore_ascii_case("bin"))
        && let Some(parent) = dir.parent()
        && marked(parent)?
    {
        return Ok(Some(parent.to_owned()));
    }
    Ok(None)
}

pub fn root() -> io::Result<Option<PathBuf>> {
    locate(&env::current_exe()?)
}

/// Resolve only a path inside the bundle, including after a move to another drive.
/// Reject stale absolute overrides instead of following a path into an older server.
pub fn local_path(root: &Path, relative: &Path) -> io::Result<PathBuf> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "便携版的数据目录必须是解压目录内的相对路径。请检查 level-name 或 desktop-plugins.json",
        )
    };
    if relative.as_os_str().is_empty()
        || !relative
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(invalid());
    }
    let mut path = root.to_owned();
    for part in relative.components() {
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(info) => {
                if !info.is_dir() || info.is_symlink() {
                    return Err(invalid());
                }
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    // Do not follow a directory junction outside the portable tree.
                    if info.file_attributes() & 0x400 != 0 {
                        return Err(invalid());
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(path)
}

/// All three portable entry points use the same plugin selection.
pub fn plugins(root: &Path) -> io::Result<PathBuf> {
    if !marked(root)? {
        return Ok(root.join("plugins"));
    }
    let relative: PathBuf = match fs::read(root.join(PLUGIN_LOCATION)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => PathBuf::from("plugins"),
        Err(e) => return Err(e),
    };
    local_path(root, &relative)
}

pub fn relative_plugins(root: &Path, selected: &Path) -> io::Result<PathBuf> {
    let selected = selected.canonicalize()?;
    let root = root.canonicalize()?;
    let relative = selected
        .strip_prefix(&root)
        .map_err(|_| io::Error::other("便携版请选择解压目录内的插件文件夹"))?;
    local_path(&root, relative)?;
    Ok(relative.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn relocated_bundle_keeps_settings_and_plugin_selection() {
        let tmp = tempfile::tempdir().unwrap();
        let first = tmp.path().join("Bamboo 初始");
        let second = tmp.path().join("Bamboo moved");
        fs::create_dir_all(first.join("bin")).unwrap();
        assert_eq!(locate(&first.join("bin/bamboo.exe")).unwrap(), None);
        fs::write(first.join(MARKER), "").unwrap();
        assert_eq!(plugins(&first).unwrap(), first.join("plugins"));
        let custom = first.join("mods/我的插件");
        fs::create_dir_all(&custom).unwrap();
        fs::write(
            first.join(PLUGIN_LOCATION),
            serde_json::to_vec(&relative_plugins(&first, &custom).unwrap()).unwrap(),
        )
        .unwrap();
        fs::rename(&first, &second).unwrap();
        for name in [
            "Bamboo.exe",
            "bin/bamboo.exe",
            "bin/bamboo-panel.exe",
            "bin/bamboo",
        ] {
            assert_eq!(locate(&second.join(name)).unwrap().as_ref(), Some(&second));
        }
        assert_eq!(plugins(&second).unwrap(), second.join("mods/我的插件"));
        assert!(relative_plugins(&second, tmp.path()).is_err());
        assert!(local_path(&second, Path::new("../world")).is_err());
        fs::write(
            second.join(PLUGIN_LOCATION),
            serde_json::to_vec(&custom).unwrap(),
        )
        .unwrap();
        assert!(plugins(&second).is_err());
    }
}
