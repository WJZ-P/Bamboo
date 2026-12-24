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

/// 假的世界线程：每个备份请求按 `answer` 处理，收到 `None` 之后的都不答。
/// A stand-in world thread that handles every backup request with `answer`.
fn online(
    dir: &Path,
    keep: usize,
    mut answer: impl FnMut(BackupRequest) + Send + 'static,
) -> Arc<Online> {
    let (inbox, receiver) = mc_bamboo_game::inbound_channel();
    thread::spawn(move || {
        while let Some(message) = receiver.recv() {
            if let Inbound::Backup(request) = message.message {
                answer(request);
            }
        }
    });
    let schedule = Schedule {
        server_dir: dir.to_path_buf(),
        world: "world".to_owned(),
        interval: HOUR,
        keep,
    };
    Online::new(schedule, inbox)
}

fn names(dir: &Path) -> Vec<String> {
    let files = std::fs::read_dir(dir.join(BACKUPS)).into_iter().flatten();
    files
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .collect()
}

#[test]
fn a_backup_verifies_and_old_automatic_ones_are_pruned() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    world(dir);
    // 停服时手动做的一份，永远不该被清理。 / A manual backup must never be pruned.
    let manual = create(dir).unwrap();
    let mut names = Vec::new();
    let backups = online(dir, 2, |request| (request.ready)(true));
    let by_hand = backups.claim(Some("world")).unwrap().run(&mut ()).unwrap();
    assert!(!by_hand.auto && !manual.auto);
    for _ in 0..3 {
        let file = backups.claim(None).unwrap().make(true, &mut ()).unwrap();
        assert!(file.auto);
        prune(&backups.schedule).unwrap();
        assert_eq!(verify(dir, &file.name, &mut ()).unwrap().files, 2);
        names.push(file.name);
        thread::sleep(Duration::from_millis(3));
    }
    let left: Vec<String> = list(dir).unwrap().into_iter().map(|f| f.name).collect();
    assert_eq!(left.len(), 4, "{left:?}");
    assert!(left.contains(&manual.name) && left.contains(&by_hand.name));
    assert!(!left.contains(&names[0]));
}

#[test]
fn a_failed_save_leaves_no_archive() {
    let temp = tempfile::tempdir().unwrap();
    world(temp.path());
    let backups = online(temp.path(), 2, |request| (request.ready)(false));
    assert!(backups.claim(None).unwrap().run(&mut ()).is_err());
    assert!(names(temp.path()).is_empty());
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

/// 做到一半被强制保存打断：那一份作废，从头再来，成的那一份里是新的内容。
/// A forced save in the middle voids that copy; the one that succeeds has the new content.
#[test]
fn a_forced_save_starts_the_backup_over() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    world(dir);
    let region = dir.join("world/region/r.0.0.mca");
    let mut times = 0;
    let holds = Arc::new(Mutex::new(Vec::new()));
    let taken = Arc::clone(&holds);
    let backups = online(dir, 2, move |request| {
        times += 1;
        taken.lock().unwrap().push(Arc::clone(&request.hold));
        if times == 1 {
            // 真的世界线程也是先作废再写。 / The real world thread also voids first.
            request.hold.void();
            std::fs::write(&region, vec![8; 8192]).unwrap();
        }
        (request.ready)(true);
    });
    let made = backups.claim(None).unwrap().run(&mut ()).unwrap();
    let holds = holds.lock().unwrap();
    assert_eq!(holds.len(), 2);
    assert!(holds.iter().all(|hold| hold.released()), "写盘都恢复了");
    let file = std::fs::File::open(dir.join(BACKUPS).join(&made.name)).unwrap();
    let mut zip = zip::ZipArchive::new(file).unwrap();
    let mut bytes = Vec::new();
    let mut entry = zip.by_name("world/region/r.0.0.mca").unwrap();
    entry.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, vec![8; 8192]);
    assert_eq!(names(dir), [made.name]);
}

/// 一直被打断就放弃，说清为什么；手动的、自动的都一样。
/// Interrupted every time, it gives up and says why.
#[test]
fn endless_forced_saves_end_in_an_explained_failure() {
    let temp = tempfile::tempdir().unwrap();
    world(temp.path());
    let backups = online(temp.path(), 2, |request| {
        request.hold.void();
        (request.ready)(true);
    });
    let error = backups.claim(None).unwrap().run(&mut ()).unwrap_err();
    assert!(Reason::of(&error).en.contains("Forced saves"), "{error}");
    assert!(names(temp.path()).is_empty());
}

/// 同一时刻只做一份。关服时正在做的停手、收拾干净，之后不再接新的；旧的备份都在。
/// One at a time. A shutdown stops the one in progress, which cleans up, and no new one begins;
/// older backups stay.
#[tokio::test(flavor = "multi_thread")]
async fn a_shutdown_waits_for_the_backup_to_clean_up() {
    struct Slow(Option<mpsc::Sender<()>>);
    impl Watch for Slow {
        fn progress(&mut self, _: u64, _: u64) {
            if let Some(began) = self.0.take() {
                began.send(()).unwrap();
                thread::sleep(Duration::from_millis(300));
            }
        }
    }
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    world(dir);
    let old = create(dir).unwrap();
    let backups = online(dir, 2, |request| (request.ready)(true));
    let error = backups.claim(Some("other")).err().unwrap();
    assert!(Reason::of(&error).en.contains("\"world\""), "{error}");
    let claimed = backups.claim(Some("world")).unwrap();
    assert_eq!(
        backups.claim(None).err().unwrap().kind(),
        io::ErrorKind::ResourceBusy
    );
    let (began, begun) = mpsc::channel();
    let working = thread::spawn(move || claimed.run(&mut Slow(Some(began))));
    begun.recv().unwrap();
    assert_eq!(names(dir).len(), 2, "正在写");
    backups.finish(None).await;
    assert_eq!(names(dir), std::slice::from_ref(&old.name));
    let error = working.join().unwrap().unwrap_err();
    assert!(Reason::of(&error).en.contains("server stopped"), "{error}");
    assert!(backups.claim(None).is_err());
    assert_eq!(list(dir).unwrap(), [old]);
}

/// 等世界落盘时叫停，马上就停，写盘也放开。
/// Cancelling while the world is still being saved takes effect at once and resumes writes.
#[test]
fn a_backup_can_be_cancelled_while_the_world_is_saving() {
    struct Stopped;
    impl Watch for Stopped {
        fn cancelled(&self) -> bool {
            true
        }
    }
    let temp = tempfile::tempdir().unwrap();
    world(temp.path());
    let held = Arc::new(Mutex::new(Vec::new()));
    let taken = Arc::clone(&held);
    let backups = online(temp.path(), 2, move |request| {
        taken.lock().unwrap().push(request)
    });
    let error = backups.claim(None).unwrap().run(&mut Stopped).unwrap_err();
    assert_eq!(Reason::of(&error).en, "Cancelled");
    assert!(
        held.lock()
            .unwrap()
            .iter()
            .all(|request| request.hold.released())
    );
    assert!(names(temp.path()).is_empty() && backups.claim(None).is_ok());
}

/// 一直不成的同一个原因只记一次，成了再不成又记。
/// A failure that repeats is recorded once, and again after a success.
#[test]
fn a_repeated_failure_is_recorded_once() {
    let temp = tempfile::tempdir().unwrap();
    let backups = online(temp.path(), 2, |_| {});
    let full = |free: u32| {
        Err(Reason::error(
            io::ErrorKind::StorageFull,
            "满了",
            &format!("{free} MiB free"),
        ))
    };
    let good = Ok(BackupInfo {
        name: "a".to_owned(),
        world: "world".to_owned(),
        size: 1,
        created_at_ms: 1,
        auto: true,
    });
    let now = millis(SystemTime::now());
    assert!(backups.settle(&full(5)).is_some());
    let next = backups.plan().next_at_ms.unwrap();
    assert!(next >= now + FIRST_DELAY.as_millis() as u64, "{next} {now}");
    assert!(backups.settle(&full(4)).is_none());
    assert!(backups.settle(&Err(io::Error::other("别的"))).is_some());
    assert!(backups.settle(&good).is_some());
    backups.succeeded(now);
    let Some(Event::Backup {
        ok, auto, error, ..
    }) = backups.settle(&full(3))
    else {
        panic!()
    };
    assert!(!ok && auto && error.unwrap().zh == "满了");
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
        let backups = online(dir, 9, |request| (request.ready)(true));
        let results: Vec<_> = (0..2)
            .map(|_| backups.claim(None).unwrap().run(&mut ()))
            .collect();
        stop.store(true, Ordering::Relaxed);
        for result in results {
            let info = result.unwrap();
            verify(dir, &info.name, &mut ()).unwrap();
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
