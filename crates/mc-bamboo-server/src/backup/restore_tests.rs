use super::*;
use mc_bamboo_storage::{level_dat::LevelData, world_dir::save_level_data};
use std::{collections::BTreeMap, fs, path::PathBuf};
use tempfile::{TempDir, tempdir};

/// 一个能打开的世界，里面的 `marker` 用来认是哪一份。 / An openable world told apart by `marker`.
fn world(path: &Path, marker: &str) {
    fs::create_dir_all(path.join("data/deep")).unwrap();
    save_level_data(&WorldDir::new(path), &LevelData::default()).unwrap();
    fs::write(path.join("session.lock"), "lock").unwrap();
    fs::write(path.join("data/deep/marker.dat"), marker).unwrap();
    fs::write(path.join("data/large.dat"), marker.repeat(200_000)).unwrap();
}

fn server(level_name: &str) -> (TempDir, PathBuf) {
    let dir = tempdir().unwrap();
    let path = dir.path().join(level_name);
    fs::write(
        dir.path().join("server.properties"),
        format!("level-name={level_name}\n"),
    )
    .unwrap();
    world(&path, "backed up");
    (dir, path)
}

fn marker(world: &Path) -> String {
    fs::read_to_string(world.join("data/deep/marker.dat")).unwrap()
}

/// 目录里的每个文件和内容。 / Every file below a directory with its bytes.
fn tree(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut left = vec![root.to_owned()];
    while let Some(dir) = left.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                left.push(path);
            } else {
                let bytes = fs::read(&path).unwrap();
                files.insert(path.strip_prefix(root).unwrap().to_owned(), bytes);
            }
        }
    }
    files
}

fn names(root: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// 恢复失败，而且除了锁文件什么都没多、没少、没变。
///
/// The restore fails and nothing but the lock file was added, removed or changed.
fn refused(root: &Path, name: &str, expected: Option<&str>) -> String {
    let before = tree(root);
    let directories = names(root);
    let error = restore(root, name, expected, &mut ())
        .unwrap_err()
        .to_string();
    let mut after = tree(root);
    after.remove(&Path::new(BACKUPS).join(LOCK));
    let mut before = before;
    before.remove(&Path::new(BACKUPS).join(LOCK));
    assert!(before == after, "files changed: {error}");
    assert_eq!(names(root), directories, "{error}");
    error
}

#[test]
fn a_restore_puts_the_backup_in_place_and_keeps_the_old_world() {
    let (dir, path) = server("我的世界");
    let root = dir.path();
    // 插件跟着世界走的数据，什么名字都一字不差地回来。
    // Plugins' data in the world comes back exactly, whatever the names.
    for name in [
        "lands/claims.db",
        "lands/changes.log",
        "lands/a.key",
        "logs/plugins/.env",
    ] {
        let file = path.join("data/bamboo_plugins").join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, name.repeat(5000)).unwrap();
    }
    fs::create_dir(path.join("data/bamboo_plugins/lands/empty")).unwrap();
    let backup = create(root).unwrap();
    let mut saved = tree(&path);
    fs::write(path.join("data/deep/marker.dat"), "played on").unwrap();
    fs::create_dir(path.join("players")).unwrap();
    fs::write(path.join("players/new.dat"), "only in the old world").unwrap();
    fs::write(path.join("notes.txt"), "not part of backups").unwrap();
    let played = tree(&path);

    let done = restore(root, &backup.name, Some("我的世界"), &mut ()).unwrap();
    let kept = done.kept.unwrap();
    assert!(kept.starts_with("我的世界-before-restore-"), "{kept}");
    assert!(safe_name(&kept) && !excluded(&kept));
    assert_eq!(
        (done.world.as_str(), done.source.as_str()),
        ("我的世界", "我的世界")
    );
    // 锁文件不进备份，开服时会重新建。 / The lock is not in backups and is made on start.
    saved.remove(Path::new("session.lock"));
    assert!(tree(&path) == saved);
    assert!(path.join("data/bamboo_plugins/lands/empty").is_dir());
    assert_eq!(done.files, saved.len());
    assert!(tree(&root.join(&kept)) == played);
    assert_eq!(list(root).unwrap(), std::slice::from_ref(&backup));
    let mut expected = vec![
        BACKUPS.to_owned(),
        "server.properties".to_owned(),
        "我的世界".to_owned(),
        kept,
    ];
    expected.sort();
    assert_eq!(names(root), expected);

    // 再恢复一次，两份旧世界都在。 / Restoring again keeps both old worlds.
    let again = restore(root, &backup.name, None, &mut ())
        .unwrap()
        .kept
        .unwrap();
    assert!(tree(&path) == saved);
    assert!(tree(&root.join(again)) == saved);
}

#[test]
fn a_backup_of_another_world_goes_into_the_configured_one() {
    let (dir, old) = server("old");
    let root = dir.path();
    let backup = create(root).unwrap();
    fs::write(root.join("server.properties"), "level-name=new\n").unwrap();
    fs::write(old.join("data/deep/marker.dat"), "old, played on").unwrap();
    world(&root.join("new"), "the new world");
    assert!(refused(root, &backup.name, Some("old")).contains("世界名称已有更新"));
    let done = restore(root, &backup.name, Some("new"), &mut ()).unwrap();
    assert_eq!((done.world.as_str(), done.source.as_str()), ("new", "old"));
    assert_eq!(marker(&root.join("new")), "backed up");
    assert_eq!(marker(&root.join(done.kept.unwrap())), "the new world");
    assert_eq!(marker(&old), "old, played on");
}

#[test]
fn a_missing_world_or_one_never_opened_can_be_restored() {
    let (dir, path) = server("world");
    let root = dir.path();
    let backup = create(root).unwrap();
    fs::remove_file(path.join("session.lock")).unwrap();
    let kept = restore(root, &backup.name, None, &mut ())
        .unwrap()
        .kept
        .unwrap();
    assert_eq!(marker(&root.join(kept)), "backed up");
    fs::remove_dir_all(&path).unwrap();
    assert_eq!(
        restore(root, &backup.name, None, &mut ()).unwrap().kept,
        None
    );
    assert_eq!(marker(&path), "backed up");
}

#[test]
fn a_world_in_use_is_left_alone() {
    let (dir, path) = server("world");
    let root = dir.path();
    let backup = create(root).unwrap();
    let running = fs::OpenOptions::new()
        .write(true)
        .open(path.join("session.lock"))
        .unwrap();
    running.try_lock().unwrap();
    // Windows 上别的句柄读不了锁住的文件，这里只比名字。
    // Another handle cannot read a locked file on Windows, so only names are compared.
    let before = names(root);
    let error = restore(root, &backup.name, None, &mut ())
        .unwrap_err()
        .to_string();
    assert!(error.contains("请先停服"), "{error}");
    assert_eq!(names(root), before);
    drop(running);
    let holder = fs::File::open(root.join(BACKUPS).join(LOCK)).unwrap();
    holder.try_lock().unwrap();
    let error = restore(root, &backup.name, None, &mut ())
        .unwrap_err()
        .to_string();
    assert!(error.contains("另一个恢复"), "{error}");
    drop(holder);
    restore(root, &backup.name, None, &mut ()).unwrap();
}

#[test]
fn a_broken_backup_changes_nothing() {
    let (dir, path) = server("world");
    let root = dir.path();
    let backup = create(root).unwrap();
    fs::write(path.join("data/deep/marker.dat"), "played on").unwrap();
    let file = root.join(BACKUPS).join(&backup.name);
    let good = fs::read(&file).unwrap();

    // 只坏一个 CRC：前面的文件都解出来了才发现。 / One bad CRC, found after other files.
    let mut bytes = good.clone();
    let offset = {
        let mut zip = zip::ZipArchive::new(io::Cursor::new(&bytes)).unwrap();
        let last = zip.len() - 1;
        zip.by_index(last).unwrap().central_header_start() as usize
    };
    bytes[offset + 16] ^= 1;
    fs::write(&file, &bytes).unwrap();
    let error = refused(root, &backup.name, None);
    assert!(error.contains("当前世界没有动"), "{error}");
    // 拷贝到一半的文件。 / A file copied only in part.
    fs::write(&file, &good[..good.len() / 2]).unwrap();
    refused(root, &backup.name, None);
    fs::write(&file, &good).unwrap();
    for name in [
        "",
        "../world",
        "bamboo-1-x.zip",
        &format!("../backups/{}", backup.name),
    ] {
        refused(root, name, None);
    }
    refused(root, &backup.name.replace("bamboo-", "bamboo-1"), None);
    restore(root, &backup.name, None, &mut ()).unwrap();
}

fn archive_with(root: &Path, write: impl FnOnce(&mut Archive) -> io::Result<()>) -> String {
    let server = super::super::root(root).unwrap();
    let backups = child(&server, BACKUPS).unwrap();
    let name = format!("bamboo-1-{}.zip", Uuid::new_v4().simple());
    publish(&backups, &name, |zip| {
        zip.set_comment(format!("{COMMENT}world"));
        write(zip)
    })
    .unwrap();
    name
}

#[test]
fn archive_paths_cannot_leave_the_world() {
    let (dir, path) = server("world");
    let root = dir.path();
    fs::create_dir(root.join(BACKUPS)).unwrap();
    let level = fs::read(path.join("level.dat")).unwrap();
    let with = |entry: &str| {
        archive_with(root, |zip| {
            zip.start_file("world/level.dat", SimpleFileOptions::default())?;
            zip.write_all(&level)?;
            zip.start_file(entry, SimpleFileOptions::default())?;
            zip.write_all(b"escaped")
        })
    };
    for entry in [
        "world/data/../../escaped.txt",
        "world/data/../escaped.txt",
        "../escaped.txt",
        "/tmp/bamboo-escaped.txt",
        "world//tmp/escaped.txt",
        "world/data/..\\..\\escaped.txt",
        "world/data/C:escaped.txt",
        "world/plugins/evil.toml",
        "world/data/session.lock",
        "server.properties",
    ] {
        let name = with(entry);
        refused(root, &name, None);
    }
    let link = archive_with(root, |zip| {
        zip.start_file("world/level.dat", SimpleFileOptions::default())?;
        zip.write_all(&level)?;
        zip.add_symlink("world/data", "../..", SimpleFileOptions::default())?;
        Ok(())
    });
    refused(root, &link, None);
    restore(root, &with("world/data/fine.dat"), None, &mut ()).unwrap();
    assert_eq!(fs::read(path.join("data/fine.dat")).unwrap(), b"escaped");
}

#[test]
fn a_backup_this_version_cannot_open_is_refused() {
    let (dir, path) = server("world");
    let root = dir.path();
    fs::create_dir(root.join(BACKUPS)).unwrap();
    let only_level = |bytes: &[u8]| {
        archive_with(root, |zip| {
            zip.start_file("world/level.dat", SimpleFileOptions::default())?;
            zip.write_all(bytes)
        })
    };
    let error = refused(root, &only_level(b"not a level.dat"), None);
    assert!(error.contains("level.dat 读不出来"), "{error}");
    let newer = root.join("newer");
    let level = LevelData {
        data_version: i32::MAX,
        ..Default::default()
    };
    save_level_data(&WorldDir::new(&newer), &level).unwrap();
    let error = refused(
        root,
        &only_level(&fs::read(newer.join("level.dat")).unwrap()),
        None,
    );
    assert!(
        error.contains("更新的 Minecraft") && !error.contains(STAGING),
        "{error}"
    );
    assert_eq!(marker(&path), "backed up");
}

#[cfg(unix)]
#[test]
fn a_linked_world_directory_is_not_replaced() {
    let (dir, path) = server("world");
    let root = dir.path();
    let backup = create(root).unwrap();
    let elsewhere = root.join("elsewhere");
    fs::rename(&path, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
    refused(root, &backup.name, None);
    fs::remove_file(&path).unwrap();
    fs::write(&path, "a file").unwrap();
    refused(root, &backup.name, None);
}

/// 分两步换的每一步都可能失败，哪一步失败旧世界都完好，而且在说好的地方。
///
/// Either step can fail; whichever does, the old world is intact and where it is said to be.
#[test]
fn two_steps_move_the_world_back_when_one_fails() {
    for fail_from in 0..5 {
        let (dir, path) = server("world");
        let server = super::super::root(dir.path()).unwrap();
        let staged = Staging::new(&server).unwrap();
        world(&dir.path().join(STAGING), "restored");
        let calls = std::cell::Cell::new(0);
        // 从第 `fail_from` 步起都失败（2 时连挪回来也失败）；4 只有第三步失败，挪得回来。
        // Everything from `fail_from` on fails (2 includes moving back); 4 fails step three
        // alone.
        let result = staged.replace_in_two_steps("world", "kept", &|from, to| {
            let call = calls.replace(calls.get() + 1);
            if call >= fail_from && fail_from < 4 || fail_from == 4 && call == 2 {
                return Err(io::Error::from(io::ErrorKind::PermissionDenied));
            }
            rename(&server, from, to)
        });
        drop(staged);
        let left = names(dir.path());
        match fail_from {
            3 => {
                result.unwrap();
                assert_eq!(marker(&path), "restored");
                assert_eq!(marker(&dir.path().join("kept")), "backed up");
            }
            2 => {
                let error = result.unwrap_err().to_string();
                assert!(error.contains("「kept」"), "{error}");
                assert_eq!(marker(&dir.path().join("kept")), "backed up");
                assert!(!path.exists());
                // 再开服时接着换上。 / The next start puts it in place.
                finish(dir.path(), "world").unwrap();
                assert_eq!(marker(&path), "restored");
            }
            _ => {
                let error = result.unwrap_err().to_string();
                assert!(error.contains("当前世界没有动"), "{fail_from} {error}");
                assert_eq!(marker(&path), "backed up");
                assert_eq!(left, ["server.properties", "world"], "{fail_from}");
            }
        }
    }
}

#[test]
fn a_restore_cut_off_by_a_power_loss_is_finished_or_cleaned_up() {
    let (dir, path) = server("world");
    let root = dir.path();
    let backup = create(root).unwrap();
    // 断在解压中途：半份留着，当前世界没动，下次恢复先清掉。
    // Cut off while extracting: half a copy remains and the next restore clears it.
    fs::create_dir(root.join(STAGING)).unwrap();
    fs::write(root.join(STAGING).join("level.dat"), "half").unwrap();
    finish(root, "world").unwrap();
    assert_eq!(marker(&path), "backed up");
    restore(root, &backup.name, None, &mut ()).unwrap();
    assert!(!root.join(STAGING).exists());
    // 断在两次改名之间。 / Cut off between the two renames.
    let ready = root.join(format!("{READY}world"));
    fs::rename(&path, root.join("kept")).unwrap();
    world(&ready, "restored");
    finish(root, "other").unwrap();
    assert!(!path.exists());
    finish(root, "world").unwrap();
    assert_eq!(marker(&path), "restored");
    assert!(!ready.exists());
    // 世界还在时不去动它。 / An existing world is left alone.
    world(&ready, "stale");
    finish(root, "world").unwrap();
    assert_eq!(marker(&path), "restored");
}
