use super::*;
use std::{collections::BTreeMap, fs, path::PathBuf};
use tempfile::{TempDir, tempdir};
use zip::ZipArchive;

fn fixture(name: &str) -> (TempDir, PathBuf) {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join("server.properties"),
        format!("level-name={name}\n"),
    )
    .unwrap();
    let world = dir.path().join(name);
    fs::create_dir(&world).unwrap();
    fs::write(world.join("level.dat"), b"level bytes").unwrap();
    fs::write(world.join("session.lock"), b"unchanged lock").unwrap();
    (dir, world)
}

fn read_zip(path: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut zip = ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
    let mut files = BTreeMap::new();
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).unwrap();
        assert!(file.enclosed_name().is_some());
        if !file.is_dir() {
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).unwrap();
            assert!(files.insert(file.name().to_owned(), bytes).is_none());
        }
    }
    files
}

#[test]
fn snapshots_the_selected_world_only_and_never_rewrites_the_source() {
    let (dir, world) = fixture("我的世界 1");
    let root = dir.path();
    assert!(list(root).unwrap().is_empty());
    assert!(!root.join(BACKUPS).exists());
    let data = (0..512_000).map(|n| (n % 239) as u8).collect::<Vec<_>>();
    let mut expected = BTreeMap::from([("我的世界 1/level.dat".into(), b"level bytes".to_vec())]);
    for entry in [
        "level.dat_old",
        "icon.png",
        "resources.zip",
        "data/minecraft/game_rules.dat",
        "players/data/saved.dat",
        "players/stats/player.json",
        "players/advancements/user.json",
        "dimensions/minecraft/the_nether/region/r.-4.1.mca",
        "datapacks/竹子/data/pack/function/start.mcfunction",
        "data/bamboo_plugins/lands/claims/one.json",
        "data/bamboo_plugins/plugins/state",
        "data/bamboo_plugins/lands/changes.log",
        "data/bamboo_plugins/lands/player.key",
        "data/bamboo_plugins/lands/logs/2026.log.gz",
        "data/bamboo_plugins/lands/plugins/backups/.env",
    ] {
        let path = world.join(entry);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, &data).unwrap();
        expected.insert(format!("我的世界 1/{entry}"), data.clone());
    }
    fs::write(root.join("bamboo.toml"), "# test\n").unwrap();
    fs::create_dir(root.join("world")).unwrap();
    fs::write(root.join("world/level.dat"), "different world").unwrap();
    for entry in [
        "logs/latest.log",
        "plugins/one/config.toml",
        "notes.txt",
        "backups/old.zip",
        "data/secret.key",
        "data/logs/recent.txt",
        "data/session.lock",
        "dimensions/server.properties",
    ] {
        let path = world.join(entry);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "do not copy").unwrap();
    }
    let paths = ["level.dat", "session.lock"].map(|f| world.join(f));
    let snapshot = || {
        paths.each_ref().map(|p| {
            (
                fs::read(p).unwrap(),
                fs::metadata(p).unwrap().modified().unwrap(),
            )
        })
    };
    let before = snapshot();
    let backup = create(root).unwrap();
    assert_eq!(before, snapshot());
    assert_eq!(backup.world, "我的世界 1");
    let path = root.join(BACKUPS).join(&backup.name);
    assert_eq!(fs::metadata(&path).unwrap().len(), backup.size);
    assert_eq!(read_zip(&path), expected);
    assert_eq!(list(root).unwrap(), std::slice::from_ref(&backup));
    let check = verify(root, &backup.name, &mut ()).unwrap();
    assert_eq!(check.files, expected.len());
    assert_eq!(
        check.uncompressed_bytes,
        expected.values().map(|v| v.len() as u64).sum::<u64>()
    );
    let json = serde_json::to_value(&backup).unwrap();
    assert_eq!(json["createdAtMs"], backup.created_at_ms);
    let second = create(root).unwrap();
    assert_ne!(second.name, backup.name);
    assert_eq!(list(root).unwrap().len(), 2);
    assert_eq!(read_zip(&path), expected);
}

#[test]
fn never_silently_snapshots_a_different_world_or_empty_level() {
    let (dir, world) = fixture("world");
    assert!(create_if_current(dir.path(), Some("other"), &mut ()).is_err());
    assert!(!dir.path().join(BACKUPS).exists());
    fs::write(world.join("level.dat"), b"").unwrap();
    assert!(create_if_current(dir.path(), Some("world"), &mut ()).is_err());
    assert!(!dir.path().join(BACKUPS).exists());
}

#[test]
fn verification_reads_even_the_last_entry_and_leaves_the_world_alone() {
    let (dir, world) = fixture("旧世界");
    let root = dir.path();
    fs::create_dir(world.join("data")).unwrap();
    fs::write(world.join("data/a.dat"), b"payload").unwrap();
    let backup = create(root).unwrap();
    let path = root.join(BACKUPS).join(&backup.name);
    // Verification still works with the original world unavailable.
    fs::rename(&world, root.join("parked")).unwrap();
    fs::remove_file(root.join("server.properties")).unwrap();
    assert_eq!(verify(root, &backup.name, &mut ()).unwrap().files, 2);
    assert!(!world.exists());
    assert!(!root.join("server.properties").exists());
    let mut bytes = fs::read(&path).unwrap();
    let offset = {
        let mut zip = ZipArchive::new(io::Cursor::new(&bytes)).unwrap();
        let file = zip.by_name("旧世界/data/a.dat").unwrap();
        file.central_header_start() as usize
    };
    // Break only the CRC, not the payload or the footer read by list().
    bytes[offset + 16] ^= 1;
    fs::write(&path, &bytes).unwrap();
    assert_eq!(list(root).unwrap(), std::slice::from_ref(&backup));
    assert!(
        verify(root, &backup.name, &mut ())
            .unwrap_err()
            .to_string()
            .contains("data/a.dat")
    );
    assert_eq!(fs::read(&path).unwrap(), bytes);
    fs::write(path, &bytes[..bytes.len() / 2]).unwrap();
    assert!(verify(root, &backup.name, &mut ()).is_err());
}

#[test]
fn verification_accepts_only_a_single_bamboo_basename_and_regular_file() {
    let (dir, _) = fixture("world");
    let root = dir.path();
    let backup = create(root).unwrap();
    for prefix in ["../backups/", "backups/", "./", "/tmp/", "..\\backups\\"] {
        assert!(verify(root, &format!("{prefix}{}", backup.name), &mut ()).is_err());
    }
    assert!(verify(root, "manual.zip", &mut ()).is_err());
    let file = root.join(BACKUPS).join(&backup.name);
    fs::hard_link(&file, root.join("link.zip")).unwrap();
    assert!(verify(root, &backup.name, &mut ()).is_err());
    assert!(timestamp("bamboo-999999999999999999-00000000000000000000000000000000.zip").is_none());
}

#[test]
fn verification_checks_the_world_root_and_file_scope() {
    let temp = tempdir().unwrap();
    let server = root(temp.path()).unwrap();
    server.create_dir(BACKUPS).unwrap();
    let backups = child(&server, BACKUPS).unwrap();
    for (first, second) in [
        ("elsewhere/level.dat", "world/data/a.dat"),
        ("world/level.dat", "elsewhere/data/a.dat"),
        ("world/level.dat", "world/data/../other"),
        ("world/level.dat", "world/plugins/plugin.toml"),
        ("world/level.dat", "world/data/session.lock"),
        ("world/level.dat", "world/data/logs/a"),
        ("world/level.dat", "world/data/bamboo_plugins/a/../../b"),
        ("world/level.dat", "world/data/bamboo_plugins/a/x:y"),
        ("world/level.dat", "world/data/bamboo_plugins_2/a.key"),
        ("world/data/level.dat", "world/icon.png"),
    ] {
        let name = format!("bamboo-1-{}.zip", Uuid::new_v4().simple());
        publish(&backups, &name, |zip| {
            zip.set_comment(format!("{COMMENT}world"));
            for entry in [first, second] {
                zip.start_file(entry, SimpleFileOptions::default())?;
                zip.write_all(b"payload")?;
            }
            Ok(())
        })
        .unwrap();
        assert!(
            verify(temp.path(), &name, &mut ()).is_err(),
            "{first}, {second}"
        );
    }
}

#[test]
fn refuses_missing_or_locked_world_and_retries_after_shutdown() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let world = root.join("world");
    assert!(create(root).is_err());
    assert!(!world.exists());
    fs::create_dir(&world).unwrap();
    let lock = world.join("session.lock");
    fs::write(world.join("level.dat"), b"level").unwrap();
    assert!(create(root).is_err());
    assert!(!lock.exists());
    fs::write(&lock, b"keep").unwrap();
    let running = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock)
        .unwrap();
    running.try_lock().unwrap();
    assert_eq!(create(root).unwrap_err().kind(), io::ErrorKind::WouldBlock);
    assert!(list(root).unwrap().is_empty());
    drop(running);
    fs::remove_file(world.join("level.dat")).unwrap();
    assert!(create(root).is_err());
    assert!(!root.join(BACKUPS).exists());
    fs::write(world.join("level.dat"), b"level").unwrap();
    create(root).unwrap();
    assert_eq!(fs::read(lock).unwrap(), b"keep");
}

#[test]
fn rejects_unsafe_and_ambiguous_level_names() {
    for name in [
        "",
        ".",
        "..",
        "a/b",
        "a\\b",
        "/world",
        "C:world",
        "X:\\world",
        "world.",
        "x ",
        "x\n",
        "NUL",
        "nul.dat",
        "COM1",
        "lpt².txt",
        "x:stream",
    ] {
        assert!(!safe_name(name), "{name:?}");
    }
    let dir = tempdir().unwrap();
    for name in [
        "..",
        "region/world",
        "C:world",
        "Backups",
        "backups",
        "logs",
        "plugins",
    ] {
        fs::write(
            dir.path().join("server.properties"),
            format!("level-name={name}\n"),
        )
        .unwrap();
        assert_eq!(
            create(dir.path()).unwrap_err().kind(),
            io::ErrorKind::InvalidInput,
            "{name}"
        );
    }
    assert!(!dir.path().join(BACKUPS).exists());
}

#[test]
fn a_hard_link_aborts_the_entire_archive_and_keeps_only_previous_backups() {
    let (dir, world) = fixture("world");
    let original = create(dir.path()).unwrap();
    fs::create_dir(world.join("data")).unwrap();
    let link = world.join("data/other.dat");
    fs::hard_link(dir.path().join("server.properties"), &link).unwrap();
    assert!(create(dir.path()).is_err());
    let entries = fs::read_dir(dir.path().join(BACKUPS))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].file_name().to_str(),
        Some(original.name.as_str())
    );
    fs::remove_file(link).unwrap();
    assert!(create(dir.path()).is_ok());
}

#[test]
fn failed_writes_and_publication_collisions_leave_no_partial_files() {
    let temp = tempdir().unwrap();
    let dir = root(temp.path()).unwrap();
    let result = publish(&dir, "new.zip", |zip| {
        zip.start_file("world/level.dat", SimpleFileOptions::default())?;
        zip.write_all(b"incomplete")?;
        Err(io::Error::from(io::ErrorKind::StorageFull))
    });
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::StorageFull);
    assert_eq!(dir.entries().unwrap().count(), 0);
    fs::write(temp.path().join("keep.zip"), b"keep").unwrap();
    assert!(publish(&dir, "keep.zip", |_| Ok(())).is_err());
    assert_eq!(dir.entries().unwrap().count(), 1);
    assert_eq!(fs::read(temp.path().join("keep.zip")).unwrap(), b"keep");
}

#[test]
fn lists_only_finished_archives_newest_first_across_worlds() {
    let (dir, _) = fixture("old");
    let original = create(dir.path()).unwrap();
    let out = dir.path().join(BACKUPS);
    let path = out.join(&original.name);
    let file = |i: u64| {
        out.join(format!(
            "bamboo-{}-{}.zip",
            original.created_at_ms + i,
            Uuid::new_v4().simple()
        ))
    };
    let count = LISTED as u64 + 3;
    for i in 1..=count {
        fs::copy(&path, file(i)).unwrap();
    }
    fs::write(file(count + 1), b"PK\x05\x06").unwrap();
    fs::write(file(count + 2), b"broken").unwrap();
    fs::copy(&path, out.join("manual.zip")).unwrap();
    fs::copy(&path, out.join("unfinished.part")).unwrap();
    fs::write(dir.path().join("server.properties"), "level-name=new\n").unwrap();
    let listed = list(dir.path()).unwrap();
    assert_eq!(listed.len(), LISTED);
    assert!(listed.iter().all(|info| !info.auto));
    for (index, info) in listed.iter().enumerate() {
        assert_eq!(info.world, "old");
        assert_eq!(
            info.created_at_ms,
            original.created_at_ms + count - index as u64
        );
    }
}

#[cfg(unix)]
#[test]
fn never_follows_links_or_reads_special_files() {
    use std::os::unix::{fs::symlink, net::UnixListener};
    let (dir, world) = fixture("world");
    let root = dir.path();
    fs::create_dir(world.join("data")).unwrap();
    // Check the output path first: a later failed traversal can leave an empty backups/.
    for name in ["backups", "world/data/link", "world/players"] {
        symlink(root, root.join(name)).unwrap();
        assert!(create(root).is_err());
        fs::remove_file(root.join(name)).unwrap();
    }
    let socket = world.join("data/socket");
    let _listener = UnixListener::bind(&socket).unwrap();
    assert!(create(root).is_err());
    fs::remove_file(socket).unwrap();
    for name in ["level.dat", "session.lock"] {
        fs::rename(world.join(name), root.join(name)).unwrap();
        symlink(root.join(name), world.join(name)).unwrap();
        assert!(create(root).is_err());
        fs::remove_file(world.join(name)).unwrap();
        fs::rename(root.join(name), world.join(name)).unwrap();
    }
    symlink(&world, root.join("alias")).unwrap();
    fs::write(root.join("server.properties"), "level-name=alias\n").unwrap();
    assert!(create(root).is_err());
}

/// 删除、下载、校验、恢复都只认列表里的名字，一字不差。
/// Deleting, downloading, checking and restoring all take only a listed name, letter for letter.
#[test]
fn only_a_listed_name_reaches_a_file() {
    let (dir, _) = fixture("world");
    let root = dir.path();
    let kept = create(root).unwrap();
    let gone = create(root).unwrap();
    let out = root.join(BACKUPS);
    let outside = root.join(&kept.name);
    fs::copy(out.join(&kept.name), &outside).unwrap();
    // 名字像、内容不是的，不在列表里，也就删不掉。
    // One that only looks right is not on the list and so cannot be deleted.
    let fake = format!("bamboo-1-{}.zip", Uuid::new_v4().simple());
    fs::write(out.join(&fake), b"notes").unwrap();
    let mut wrong = vec![
        fake.clone(),
        String::new(),
        ".".to_owned(),
        "..".to_owned(),
        "../server.properties".to_owned(),
        format!("../{}", kept.name),
        format!("./{}", kept.name),
        format!("../{BACKUPS}/{}", kept.name),
        format!("{}/", kept.name),
        format!("{}\0", kept.name),
        kept.name.to_uppercase(),
        kept.name.replace("bamboo", "Bamboo"),
        outside.to_str().unwrap().to_owned(),
    ];
    // 只有编号的字母大小写不同：在不分大小写的盘上打开的是同一个文件。
    // Only the case of the id differs, which opens the same file on some disks.
    let (head, id) = kept.name.rsplit_once('-').unwrap();
    let id = id.strip_suffix(".zip").unwrap();
    if id != id.to_uppercase() {
        wrong.push(format!("{head}-{}.zip", id.to_uppercase()));
    }
    #[cfg(unix)]
    {
        let link = format!("bamboo-2-{}.zip", Uuid::new_v4().simple());
        std::os::unix::fs::symlink(&outside, out.join(&link)).unwrap();
        wrong.push(link);
        let hard = format!("bamboo-3-{}.zip", Uuid::new_v4().simple());
        fs::hard_link(&outside, out.join(&hard)).unwrap();
        wrong.push(hard);
    }
    let before = fs::read_dir(&out).unwrap().count();
    for name in &wrong {
        assert!(delete(root, name).is_err(), "{name}");
        assert!(open(root, name).is_err(), "{name}");
        assert!(path(root, name).is_err(), "{name}");
        assert!(verify(root, name, &mut ()).is_err(), "{name}");
        assert!(restore(root, name, None, &mut ()).is_err(), "{name}");
    }
    assert_eq!(fs::read_dir(&out).unwrap().count(), before);
    assert!(outside.exists() && root.join("server.properties").exists());

    let (mut file, info) = open(root, &gone.name).unwrap();
    assert_eq!(info, gone);
    assert_eq!(io::copy(&mut file, &mut io::sink()).unwrap(), gone.size);
    drop(file);
    delete(root, &gone.name).unwrap();
    let error = delete(root, &gone.name).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert!(Reason::of(&error).en.contains("no such backup"));
    assert_eq!(list(root).unwrap(), [kept]);
}

/// 整个 `backups` 是个链接时，外面那个目录里的一样都不碰。
/// With `backups` itself a link, nothing in the folder it points to is touched.
#[cfg(unix)]
#[test]
fn a_linked_backup_folder_is_refused() {
    let (dir, _) = fixture("world");
    let root = dir.path();
    let made = create(root).unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let real = elsewhere.path().join("real");
    fs::rename(root.join(BACKUPS), &real).unwrap();
    std::os::unix::fs::symlink(&real, root.join(BACKUPS)).unwrap();
    assert!(delete(root, &made.name).is_err() && open(root, &made.name).is_err());
    assert!(real.join(&made.name).exists());
}

/// 看着的人能一直看到进度，叫停之后不留半个文件，旧的还在。
/// Progress reaches the end, and stopping leaves the old backup and no half file.
#[test]
fn a_watched_backup_reports_progress_and_stops_when_told() {
    struct Watcher {
        steps: Vec<Step>,
        seen: Vec<(u64, u64)>,
        stop_after: usize,
    }
    impl Watch for Watcher {
        fn step(&mut self, step: Step) {
            self.steps.push(step);
        }
        fn progress(&mut self, done: u64, whole: u64) {
            self.seen.push((done, whole));
        }
        fn cancelled(&self) -> bool {
            self.seen.len() >= self.stop_after
        }
    }
    let watcher = |stop_after| Watcher {
        steps: Vec::new(),
        seen: Vec::new(),
        stop_after,
    };
    let (dir, _) = fixture("world");
    let root = dir.path();
    // 上次被杀掉时留下的半份也清掉。 / Half a file left by a killed run goes too.
    let half = root.join(BACKUPS).join(format!(".{}.part", "a".repeat(32)));
    std::fs::create_dir_all(root.join(BACKUPS)).unwrap();
    std::fs::write(&half, "half").unwrap();
    let mut all = watcher(usize::MAX);
    let made = create_if_current(root, None, &mut all).unwrap();
    assert!(!half.exists());
    assert_eq!(all.steps, [Step::Packing]);
    assert!(all.seen.is_sorted() && !all.seen.is_empty());
    let (done, whole) = *all.seen.last().unwrap();
    assert!(done > 0 && done <= whole, "{done} {whole}");
    let mut check = watcher(usize::MAX);
    verify(root, &made.name, &mut check).unwrap();
    let (done, whole) = *check.seen.last().unwrap();
    assert_eq!(done, whole);

    let before = fs::read(root.join("world/level.dat")).unwrap();
    for stop_after in 0..all.seen.len() {
        let error = create_if_current(root, None, &mut watcher(stop_after)).unwrap_err();
        assert_eq!(Reason::of(&error).en, "Cancelled");
    }
    for stop_after in 0..check.seen.len() {
        assert!(verify(root, &made.name, &mut watcher(stop_after)).is_err());
        let error = restore(root, &made.name, None, &mut watcher(stop_after)).unwrap_err();
        assert_eq!(Reason::of(&error).en, "Cancelled");
    }
    let files: Vec<_> = fs::read_dir(root.join(BACKUPS))
        .unwrap()
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .filter(|name| name != ".restore.lock")
        .collect();
    assert_eq!(files, [made.name]);
    assert_eq!(fs::read(root.join("world/level.dat")).unwrap(), before);
    assert!(!root.join(".bamboo-restore-part").exists());
}

/// 别的进程正开着这个目录时，它可能正在备份另一个世界（设置改了还没重启）：半份的不能删。
/// Another process that has the directory open may be backing up a different world, after a change
/// of settings that waits for a restart. Its unfinished file must stay.
#[test]
fn a_backup_leaves_the_unfinished_file_of_another_process() {
    let (dir, _) = fixture("world");
    let root = dir.path();
    let theirs = root.join(BACKUPS).join(format!(".{}.part", "a".repeat(32)));
    fs::create_dir_all(root.join(BACKUPS)).unwrap();
    fs::write(&theirs, "being written").unwrap();
    let other = fs::File::create(root.join("bamboo.lock")).unwrap();
    other.try_lock().unwrap();
    create(root).unwrap();
    assert!(theirs.exists());
    drop(other);
    create(root).unwrap();
    assert!(!theirs.exists());
}

/// 插件目录里收不了的东西只丢它自己，世界照样有备份。
/// What cannot be stored inside a plugin's directory costs only itself.
#[cfg(unix)]
#[test]
fn a_plugins_odd_files_do_not_cost_the_world_its_backup() {
    let (dir, world) = fixture("world");
    let mine = world.join("data/bamboo_plugins/lands");
    fs::create_dir_all(mine.join("deep")).unwrap();
    fs::write(mine.join("claims.json"), "claims").unwrap();
    fs::write(mine.join("deep/more"), "more").unwrap();
    fs::write(mine.join("12:30"), "a colon").unwrap();
    fs::hard_link(dir.path().join("server.properties"), mine.join("hard")).unwrap();
    std::os::unix::fs::symlink(dir.path(), mine.join("soft")).unwrap();
    std::os::unix::net::UnixListener::bind(mine.join("socket")).unwrap();
    let backup = create(dir.path()).unwrap();
    verify(dir.path(), &backup.name, &mut ()).unwrap();
    let files = read_zip(&dir.path().join(BACKUPS).join(&backup.name));
    let names: Vec<_> = files.keys().map(String::as_str).collect();
    let expected = [
        "world/data/bamboo_plugins/lands/claims.json",
        "world/data/bamboo_plugins/lands/deep/more",
        "world/level.dat",
    ];
    assert_eq!(names, expected);
}
