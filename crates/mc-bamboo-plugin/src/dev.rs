//! 开发重启的状态搬运和库副本。 / State carrying and library copies for dev restarts.
//!
//! 不改 ABI：宿主只在开发重启时放一个标记文件，SDK 在 `on_disable` 里看到它才把状态写进
//! `plugins/.dev-state/<id>.bin`；新进程的 `on_load` 读回。宿主在插件 `on_load` 成功后删掉
//! 它的文件，全部装完删标记。
//! No ABI change: the host drops a marker only for a dev restart; the SDK writes
//! `plugins/.dev-state/<id>.bin` in `on_disable` when it sees it, and `on_load` reads it back.
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use tracing::warn;

use crate::{
    HookTable,
    manifest::{Candidate, package},
};

/// `plugins/` 下放搬运状态的目录。 / Directory under `plugins/` holding carried state.
pub const DEV_STATE_DIR: &str = ".dev-state";

/// 这个文件存在时，插件在 `on_disable` 里保存开发状态。
/// While this file exists, plugins save their dev state in `on_disable`.
pub const DEV_STATE_MARKER: &str = "restarting";

const COPIES_DIR: &str = "dev-restart";

impl HookTable {
    /// 开发重启前调用：建状态目录和标记，之后的 `on_disable` 会存状态。静态登记的表没有
    /// 目录，返回 `Ok(false)`。
    /// Before a dev restart: create the state directory and marker so the following
    /// `on_disable` calls save state. Statically registered tables have no directory.
    pub fn prepare_dev_restart(&self) -> io::Result<bool> {
        let Some(directory) = &self.frozen.directory else {
            return Ok(false);
        };
        let dir = directory.join(DEV_STATE_DIR);
        fs::create_dir_all(&dir)?;
        fs::write(dir.join(DEV_STATE_MARKER), [])?;
        Ok(true)
    }

    /// 动态发现时的 `plugins/` 目录。 / The `plugins/` directory of a dynamic discovery.
    pub fn directory(&self) -> Option<&Path> {
        self.frozen.directory.as_deref()
    }
}

/// 新进程装载时的清理：只有状态目录存在时才做事。 / Startup cleanup, only when the directory exists.
pub(crate) struct State(Option<PathBuf>);

impl State {
    pub fn open(plugins: &Path) -> Self {
        let dir = plugins.join(DEV_STATE_DIR);
        Self(
            dir.symlink_metadata()
                .is_ok_and(|meta| meta.is_dir())
                .then_some(dir),
        )
    }

    /// 插件 `on_load` 成功，它的状态已经交回或者不要了。 / The plugin loaded; its state is done.
    pub fn consumed(&self, id: &str) {
        if let Some(dir) = &self.0 {
            remove(&dir.join(format!("{id}.bin")));
        }
    }

    /// 全部装完：删标记，目录空了就删目录。装载失败的插件的状态留到下次。
    /// All loaded: remove the marker, and the directory once empty. A failed plugin keeps
    /// its state for the next start.
    pub fn finish(self) {
        if let Some(dir) = self.0 {
            remove(&dir.join(DEV_STATE_MARKER));
            let _ = fs::remove_dir(&dir);
        }
    }
}

fn remove(path: &Path) {
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => warn!(path = %path.display(), %e, "cannot remove plugin dev state"),
    }
}

/// 进程内重启用的库副本。 / Library copies for an in-process restart.
pub(crate) struct Copies(PathBuf);

impl Copies {
    pub fn new(plugins: &Path) -> Self {
        let dir = plugins
            .parent()
            .unwrap_or(plugins)
            .join(crate::manifest::CACHE_DIR)
            .join(COPIES_DIR);
        // 上一次的副本：Unix 上映像已在内存里，可以删；Windows 上还映射着的删不掉，留着。
        // Earlier copies: removable on Unix while mapped; Windows keeps the mapped ones.
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let _ = if path.is_dir() {
                    fs::remove_dir_all(path)
                } else {
                    fs::remove_file(path)
                };
            }
        }
        Self(dir)
    }

    pub fn copy(&self, candidate: &Candidate) -> Result<PathBuf, String> {
        static GENERATION: AtomicU64 = AtomicU64::new(0);
        let generation = GENERATION.fetch_add(1, Ordering::Relaxed);
        fs::create_dir_all(&self.0).map_err(|e| e.to_string())?;
        let mut name = format!(
            "{}-{}-{generation}",
            candidate.manifest.id,
            std::process::id()
        );
        // 带着别的动态库的整个文件夹都拷，它们要在旁边才找得到。
        // With other libraries along the whole folder is copied, for it finds them beside itself.
        if let Some(folder) = package::shared_folder(&candidate.library) {
            let target = self.0.join(name);
            fs::create_dir(&target).map_err(|e| e.to_string())?;
            for entry in fs::read_dir(folder).map_err(|e| e.to_string())? {
                let entry = entry.map_err(|e| e.to_string())?;
                fs::copy(entry.path(), target.join(entry.file_name()))
                    .map_err(|e| e.to_string())?;
            }
            return Ok(target.join(candidate.library.file_name().unwrap_or_default()));
        }
        if let Some(ext) = candidate.library.extension().and_then(|e| e.to_str()) {
            name.push('.');
            name.push_str(ext);
        }
        let target = self.0.join(name);
        fs::copy(&candidate.library, &target).map_err(|e| e.to_string())?;
        Ok(target)
    }
}
