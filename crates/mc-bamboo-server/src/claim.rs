//! 占住一个服务器目录：日志、大事记、运行标记这些整个目录只有一份的文件，同一时刻只让一个进程写。
//!
//! 占的是 `bamboo.lock` 上的文件锁。进程一没（被杀、断电也算），系统自己就放开了，所以占得到
//! 就说明上一个用它的进程已经不在。文件本身是空的，用完留着。
//!
//! Claims a server directory, so that the files it has one of (the log, the timeline, the run marker)
//! are written by one process at a time.
//!
//! The claim is a file lock on `bamboo.lock`. The system lets go of it once the process is gone,
//! even killed or powered off, so getting it proves that the previous owner no longer runs. The
//! file itself is empty and stays behind.

use std::{
    fs::{File, OpenOptions, TryLockError},
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError, Weak},
};

const LOCK_FILE: &str = "bamboo.lock";

/// 占着的目录，最后一份丢掉时放开。 / A claimed directory, let go with the last copy.
#[derive(Clone)]
pub(crate) struct Claim {
    _lock: Arc<File>,
}

static HELD: Mutex<Vec<(PathBuf, Weak<File>)>> = Mutex::new(Vec::new());

/// 占住 `directory`。同一个进程里可以占好几次，是同一把锁；别的进程占着时返回 `None`，写不了
/// 这个目录时报错。
///
/// Claim `directory`. The same process may do so repeatedly and shares one lock. `None` means
/// another process has it; an error, that the directory cannot be written.
pub(crate) fn claim(directory: &Path) -> io::Result<Option<Claim>> {
    // 有的盘（Windows 上的内存盘）给不出真实路径，照样能用。
    // Some drives, such as RAM disks on Windows, have no real path to give; they still work.
    let path = directory
        .canonicalize()
        .unwrap_or_else(|_| directory.to_path_buf())
        .join(LOCK_FILE);
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    held.retain(|(_, lock)| lock.strong_count() > 0);
    let ours = held.iter().find(|(claimed, _)| *claimed == path);
    if let Some(lock) = ours.and_then(|(_, lock)| lock.upgrade()) {
        return Ok(Some(Claim { _lock: lock }));
    }
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)?;
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(None),
        // 有的网络盘没有文件锁。当成没有别人在用，总比什么都不记好。
        // Some network drives have no file locks. Taking the directory for ours beats keeping no
        // records at all.
        Err(TryLockError::Error(error)) => {
            tracing::debug!(%error, path = %path.display(), "file locks are not available");
        }
    }
    let lock = Arc::new(file);
    held.push((path, Arc::downgrade(&lock)));
    Ok(Some(Claim { _lock: lock }))
}

/// 别的进程正占着 `directory`。只看，不留下文件。
/// Another process has `directory`. Looks without leaving a file behind.
pub(crate) fn held_elsewhere(directory: &Path) -> bool {
    directory.join(LOCK_FILE).exists() && matches!(claim(directory), Ok(None))
}

/// 命令行版重新执行自己、又不能换掉原来的进程时（Windows）：两个进程会同时活着，先让出目录，
/// 新的那个才占得到。
///
/// Where the CLI cannot replace its own process to restart (Windows), both live for a while:
/// give the directories up first, or the new one could not claim them.
#[cfg(any(not(unix), test))]
pub(crate) fn hand_over() {
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    for lock in held.drain(..).filter_map(|(_, lock)| lock.upgrade()) {
        if let Err(error) = lock.unlock() {
            tracing::warn!(%error, "could not let go of the server directory");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_directory_is_shared_within_the_process_and_closed_to_others() {
        let directory = tempfile::tempdir().unwrap();
        let first = claim(directory.path()).unwrap().expect("没人占着");
        let again = claim(&directory.path().join(".")).unwrap();
        assert!(again.is_some(), "同一个进程可以再占一次");
        // 别的进程手里是另一个文件句柄。 / Another process would have its own handle.
        let other = File::open(directory.path().join(LOCK_FILE)).unwrap();
        assert!(matches!(other.try_lock(), Err(TryLockError::WouldBlock)));
        drop(first);
        assert!(matches!(other.try_lock(), Err(TryLockError::WouldBlock)));
        drop(again);
        other.try_lock().expect("最后一份丢掉就放开");
        assert!(claim(directory.path()).unwrap().is_none());
        assert!(claim(&directory.path().join("missing")).is_err());
    }

    /// 让出全部目录，会影响同一进程里别的测试，所以自己开一个进程。
    /// Gives up every directory, which other tests in this process hold; runs in its own.
    #[test]
    fn a_successor_can_claim_what_was_handed_over() {
        if std::env::var_os("BAMBOO_TEST_HAND_OVER").is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .env("BAMBOO_TEST_HAND_OVER", "1")
                .args([
                    "--exact",
                    "claim::tests::a_successor_can_claim_what_was_handed_over",
                ])
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let _held = claim(directory.path()).unwrap().expect("没人占着");
        let successor = File::open(directory.path().join(LOCK_FILE)).unwrap();
        assert!(successor.try_lock().is_err());
        hand_over();
        successor.try_lock().expect("旧的还活着也占得到");
    }
}
