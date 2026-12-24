use super::*;

const HOUR: Duration = Duration::from_secs(3600);

#[test]
fn due_needs_play_and_the_interval() {
    let now = SystemTime::UNIX_EPOCH + HOUR * 100;
    let at = |hours: u64| Some(hours * 3_600_000);
    let day = HOUR * 24;
    assert!(!due(None, Duration::ZERO, false, day, now));
    assert!(!due(None, FIRST_DELAY - POLL, true, day, now));
    assert!(due(None, FIRST_DELAY, true, day, now));
    assert!(!due(at(77), HOUR, true, day, now));
    assert!(due(at(76), POLL, true, day, now));
    assert!(!due(at(1), HOUR, false, day, now), "没人玩过就不备份");
    assert!(due(at(200), POLL, true, day, now), "时钟往回拨");
}

/// 关服要等这条线程结束：两次检查之间的等待必须马上醒来，不能让关服白等几秒。
/// Shutdown joins this thread, so the wait between two checks must end at once.
#[test]
fn the_wait_between_checks_ends_when_asked_to_stop() {
    let stop = CancellationToken::new();
    let asked = stop.clone();
    let waiting = thread::spawn(move || wait(HOUR, &asked));
    stop.cancel();
    waiting.thread().unpark();
    assert!(!waiting.join().unwrap());
    assert!(wait(Duration::from_millis(1), &CancellationToken::new()));
}

fn world(dir: &Path) {
    std::fs::create_dir_all(dir.join("world/region")).unwrap();
    std::fs::write(dir.join("world/level.dat"), b"level").unwrap();
    std::fs::write(dir.join("world/session.lock"), "☃").unwrap();
    std::fs::write(dir.join("world/region/r.0.0.mca"), vec![7; 8192]).unwrap();
}

/// 假的世界线程：收到备份请求就按 `answer` 处理。
/// A stand-in world thread that handles one backup request with `answer`.
fn with_world(
    dir: &Path,
    keep: usize,
    answer: impl FnOnce(BackupRequest) + Send + 'static,
) -> io::Result<BackupInfo> {
    let (inbox, receiver) = mc_bamboo_game::inbound_channel();
    let serving = thread::spawn(move || {
        loop {
            match receiver.try_recv() {
                Some(message) => {
                    if let Inbound::Backup(request) = message.message {
                        return answer(request);
                    }
                }
                None => thread::sleep(Duration::from_millis(5)),
            }
        }
    });
    let schedule = Schedule {
        server_dir: dir.to_path_buf(),
        world: "world".to_owned(),
        interval: HOUR,
        keep,
    };
    let result = back_up(&schedule, &inbox, &CancellationToken::new());
    serving.join().unwrap();
    if result.is_ok() {
        prune(&schedule).unwrap();
    }
    result
}

#[test]
fn a_backup_verifies_and_old_automatic_ones_are_pruned() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    world(dir);
    // 停服时手动做的一份，永远不该被清理。 / A manual backup must never be pruned.
    let manual = create(dir).unwrap();
    let mut names = Vec::new();
    for _ in 0..3 {
        let file = with_world(dir, 2, |request| (request.ready)(true)).unwrap();
        assert_eq!(verify(dir, &file.name).unwrap().files, 2);
        names.push(file.name);
        thread::sleep(Duration::from_millis(3));
    }
    let left: Vec<String> = list(dir).unwrap().into_iter().map(|f| f.name).collect();
    assert_eq!(left.len(), 3, "{left:?}");
    assert!(left.contains(&manual.name) && !left.contains(&names[0]));
}

#[test]
fn a_failed_save_leaves_no_archive() {
    let temp = tempfile::tempdir().unwrap();
    world(temp.path());
    assert!(with_world(temp.path(), 2, |request| (request.ready)(false)).is_err());
    assert!(list(temp.path()).unwrap().is_empty());
}

#[test]
fn leftovers_are_removed_but_other_files_stay() {
    let temp = tempfile::tempdir().unwrap();
    let backups = temp.path().join(BACKUPS);
    std::fs::create_dir_all(&backups).unwrap();
    let part = backups.join(format!(".{}.part", Uuid::new_v4().simple()));
    let mine = backups.join("my-notes.part");
    std::fs::write(&part, b"x").unwrap();
    std::fs::write(&mine, b"x").unwrap();
    remove_leftovers(temp.path());
    assert!(!part.exists() && mine.exists());
}

/// 开着服备份时插件一直在写自己的文件、换文件、删文件：备份照样做成，写着的那个是开头一段，
/// 没动的一字不差。
///
/// A plugin appends to, replaces and deletes its files all through a live backup: the backup still
/// succeeds, the growing file holds its beginning and untouched ones are exact.
#[test]
fn a_plugin_writing_all_along_does_not_stop_the_backup() {
    use std::io::Write as _;
    use std::sync::atomic::{AtomicBool, Ordering};
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    world(dir);
    let mine = dir.join("world/data/bamboo_plugins/lands");
    std::fs::create_dir_all(&mine).unwrap();
    std::fs::write(mine.join("claims.db"), vec![9; 300_000]).unwrap();
    let line = b"0123456789abcdef";
    std::fs::write(mine.join("history.log"), line.repeat(1 << 18)).unwrap();
    // 大文件走另一条路。 / Large files take another path.
    std::fs::write(mine.join("large.log"), line.repeat(65 << 16)).unwrap();
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        for name in ["history.log", "large.log"] {
            let (path, stop) = (mine.join(name), &stop);
            scope.spawn(move || {
                let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
                while !stop.load(Ordering::Relaxed) {
                    file.write_all(line).unwrap();
                }
            });
        }
        scope.spawn(|| {
            for n in 0_u64.. {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let folder = mine.join(format!("trade-{}", n % 7));
                std::fs::create_dir_all(&folder).unwrap();
                std::fs::write(folder.join("new"), n.to_string()).unwrap();
                std::fs::rename(folder.join("new"), mine.join("index")).unwrap();
                // Windows 不让删别人正翻看的文件夹，备份看完就行。
                // Windows keeps a folder while someone lists it, here the backup for a moment.
                while let Err(error) = std::fs::remove_dir_all(&folder) {
                    if !cfg!(windows) {
                        panic!("{error}");
                    }
                    if !folder.exists() {
                        break;
                    }
                    thread::sleep(std::time::Duration::from_millis(1));
                }
            }
        });
        let results: Vec<_> = (0..2)
            .map(|_| with_world(dir, 9, |request| (request.ready)(true)))
            .collect();
        stop.store(true, Ordering::Relaxed);
        for result in results {
            let info = result.unwrap();
            verify(dir, &info.name).unwrap();
            let file = std::fs::File::open(dir.join(BACKUPS).join(&info.name)).unwrap();
            let mut zip = zip::ZipArchive::new(file).unwrap();
            let mut read = |name: &str| {
                let mut bytes = Vec::new();
                let path = format!("world/data/bamboo_plugins/lands/{name}");
                zip.by_name(&path).unwrap().read_to_end(&mut bytes).unwrap();
                bytes
            };
            assert_eq!(read("claims.db"), vec![9; 300_000]);
            for (name, least) in [("history.log", 1 << 22), ("large.log", 65 << 20)] {
                let bytes = read(name);
                assert!(bytes.len() >= least, "{name}: {}", bytes.len());
                assert!(
                    bytes.chunks(16).all(|part| line.starts_with(part)),
                    "{name}"
                );
            }
        }
    });
}
