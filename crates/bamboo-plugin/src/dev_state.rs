//! 开发重启的状态文件。宿主只在开发重启时放标记，这里看到标记才写。
//! Dev-restart state files: written only while the host's marker exists.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

use crate::{Logger, Plugin, abi};

/// `plugins/` 下放搬运状态的目录，和宿主一致。 / State directory under `plugins/`, as on the host.
pub const DEV_STATE_DIR: &str = ".dev-state";

/// 宿主在开发重启前放的标记文件名。 / The marker file the host creates before a dev restart.
pub const DEV_STATE_MARKER: &str = "restarting";

/// `<plugins>/.dev-state/<id>.bin`，`dir` 是 `<plugins>/<id>`。 / State file of a plugin directory.
fn file(dir: &Path) -> Option<PathBuf> {
    let id = dir.file_name()?.to_str()?;
    Some(dir.parent()?.join(DEV_STATE_DIR).join(format!("{id}.bin")))
}

pub(crate) fn read(dir: &Path, log: Logger) -> Option<Vec<u8>> {
    let path = file(dir)?;
    match fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => {
            log.log(
                abi::LOG_WARN,
                &format!("cannot read dev state {}: {e}", path.display()),
            );
            None
        }
    }
}

pub(crate) fn save<P: Plugin>(dir: &Path, plugin: &P, log: Logger) {
    let Some(path) = file(dir) else {
        return;
    };
    let Some(state_dir) = path.parent() else {
        return;
    };
    if !state_dir.join(DEV_STATE_MARKER).is_file() {
        return;
    }
    let bytes = plugin.save_dev_state();
    if bytes.is_empty() {
        return;
    }
    // 先写临时文件再改名，进程中途死掉也不会留下半个状态。
    // Write then rename, so a crash never leaves half a state behind.
    let partial = path.with_extension("bin.partial");
    if let Err(e) = fs::write(&partial, &bytes).and_then(|()| fs::rename(&partial, &path)) {
        log.log(
            abi::LOG_WARN,
            &format!("cannot save dev state {}: {e}", path.display()),
        );
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use crate::{Registrar, Status, abi};

    static SEEN: AtomicU64 = AtomicU64::new(u64::MAX);

    struct Counter(AtomicU64);

    impl crate::Plugin for Counter {
        fn on_load(_: &Registrar) -> Result<Self, Status> {
            Ok(Self(AtomicU64::new(0)))
        }
        fn on_enable(&self) -> Status {
            SEEN.store(self.0.load(Ordering::Relaxed), Ordering::Relaxed);
            self.0.fetch_add(5, Ordering::Relaxed);
            Status::OK
        }
        fn on_disable(&self) -> Status {
            self.0.fetch_add(1, Ordering::Relaxed);
            Status::OK
        }
        fn save_dev_state(&self) -> Vec<u8> {
            self.0.load(Ordering::Relaxed).to_le_bytes().to_vec()
        }
        fn restore_dev_state(&mut self, state: &[u8]) {
            if let Ok(bytes) = state.try_into() {
                self.0 = AtomicU64::new(u64::from_le_bytes(bytes));
            }
        }
    }

    mod entry {
        crate::export_plugin!(super::Counter, static_when = test);
    }

    fn cycle(dir: &std::path::Path) -> u64 {
        extern "C" fn log(_: u8, _: abi::Str) -> Status {
            Status::OK
        }
        extern "C" fn listen(_: u16, _: u8, _: u8, _: Option<abi::ListenerFn>, _: u64) -> Status {
            Status::OK
        }
        let host = abi::HostTable {
            size: size_of::<abi::HostTable>() as u32,
            abi_minor: abi::ABI_MINOR,
            log: Some(log),
            listen: Some(listen),
            ..Default::default()
        };
        let path = dir.to_str().unwrap();
        let info = abi::LoadInfo {
            size: size_of::<abi::LoadInfo>() as u32,
            plugin_dir: abi::Str::borrowed(path),
        };
        let desc = unsafe { &*entry::bamboo_plugin_v1() };
        assert_eq!(unsafe { (desc.on_load.unwrap())(&host, &info) }, Status::OK);
        assert_eq!(unsafe { (desc.on_enable.unwrap())() }, Status::OK);
        assert_eq!(unsafe { (desc.on_disable.unwrap())() }, Status::OK);
        SEEN.load(Ordering::Relaxed)
    }

    #[test]
    fn state_is_saved_only_under_the_marker_and_handed_back_on_load() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("counter");
        std::fs::create_dir(&dir).unwrap();
        let state = root.path().join(super::DEV_STATE_DIR);
        let file = state.join("counter.bin");

        assert_eq!(cycle(&dir), 0);
        assert!(!state.exists(), "a normal shutdown must not save state");

        std::fs::create_dir(&state).unwrap();
        std::fs::write(state.join(super::DEV_STATE_MARKER), []).unwrap();
        assert_eq!(cycle(&dir), 0);
        assert_eq!(std::fs::read(&file).unwrap(), 6u64.to_le_bytes());

        std::fs::remove_file(state.join(super::DEV_STATE_MARKER)).unwrap();
        assert_eq!(cycle(&dir), 6, "the saved counter comes back on load");
        assert_eq!(std::fs::read(&file).unwrap(), 6u64.to_le_bytes());
    }
}
