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
    let check = verify(root, &backup.name).unwrap();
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
    assert!(create_if_current(dir.path(), Some("other")).is_err());
    assert!(!dir.path().join(BACKUPS).exists());
    fs::write(world.join("level.dat"), b"").unwrap();
    assert!(create_if_current(dir.path(), Some("world")).is_err());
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
    assert_eq!(verify(root, &backup.name).unwrap().files, 2);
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
        verify(root, &backup.name)
            .unwrap_err()
            .to_string()
            .contains("data/a.dat")
    );
    assert_eq!(fs::read(&path).unwrap(), bytes);
    fs::write(path, &bytes[..bytes.len() / 2]).unwrap();
    assert!(verify(root, &backup.name).is_err());
}

#[test]
fn verification_accepts_only_a_single_bamboo_basename_and_regular_file() {
    let (dir, _) = fixture("world");
    let root = dir.path();
    let backup = create(root).unwrap();
    for prefix in ["../backups/", "backups/", "./", "/tmp/", "..\\backups\\"] {
        assert!(verify(root, &format!("{prefix}{}", backup.name)).is_err());
    }
    assert!(verify(root, "manual.zip").is_err());
    let file = root.join(BACKUPS).join(&backup.name);
    fs::hard_link(&file, root.join("link.zip")).unwrap();
    assert!(verify(root, &backup.name).is_err());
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
        assert!(verify(temp.path(), &name).is_err(), "{first}, {second}");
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
    for i in 1..=53 {
        fs::copy(&path, file(i)).unwrap();
    }
    fs::write(file(54), b"PK\x05\x06").unwrap();
    fs::write(file(55), b"broken").unwrap();
    fs::copy(&path, out.join("manual.zip")).unwrap();
    fs::copy(&path, out.join("unfinished.part")).unwrap();
    fs::write(dir.path().join("server.properties"), "level-name=new\n").unwrap();
    let listed = list(dir.path()).unwrap();
    assert_eq!(listed.len(), 50);
    for (index, info) in listed.iter().enumerate() {
        assert_eq!(info.world, "old");
        assert_eq!(
            info.created_at_ms,
            original.created_at_ms + 53 - index as u64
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
    verify(dir.path(), &backup.name).unwrap();
    let files = read_zip(&dir.path().join(BACKUPS).join(&backup.name));
    let names: Vec<_> = files.keys().map(String::as_str).collect();
    let expected = [
        "world/data/bamboo_plugins/lands/claims.json",
        "world/data/bamboo_plugins/lands/deep/more",
        "world/level.dat",
    ];
    assert_eq!(names, expected);
}
