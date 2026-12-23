use std::{collections::BTreeMap, io::Write};

use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

use super::*;
use crate::{
    BadLibrary, Layout, PluginState,
    check::samples::native,
    manifest::package::{CACHE_DIR, file_digest},
};

struct Place {
    root: tempfile::TempDir,
    shelf: Shelf,
    next: std::cell::Cell<u32>,
}

/// 打一个包时能改的地方。 / What a test can change about a package.
type Files<'a> = Vec<(&'a str, Vec<u8>)>;

impl Place {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let plugins = root.path().join("plugins");
        fs::create_dir(&plugins).unwrap();
        Self {
            root,
            shelf: Shelf::new(&plugins),
            next: Default::default(),
        }
    }

    fn at(&self, name: &str) -> PathBuf {
        self.shelf.plugins.join(name)
    }

    /// 收到一个包。 / Receive a package.
    fn receive(&self, bytes: &[u8]) -> PathBuf {
        let next = self.next.replace(self.next.get() + 1);
        let path = self.shelf.incoming().unwrap().join(format!("{next}.zip"));
        fs::write(&path, bytes).unwrap();
        path
    }

    fn draft(&self, bytes: &[u8]) -> Draft {
        self.shelf.inspect(&self.receive(bytes)).unwrap()
    }

    fn install(&self, bytes: &[u8]) -> Outcome<Installed> {
        let path = self.receive(bytes);
        let draft = self.shelf.inspect(&path)?;
        self.shelf.install(&path, &draft)
    }

    fn loose(&self, id: &str, version: &str) {
        let library = libloading::library_filename(id);
        let folder = self.at(id).join("lib").join(crate::TARGET);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(library), native(version)).unwrap();
        fs::write(self.at(id).join("plugin.toml"), manifest(id, version, "")).unwrap();
    }

    /// 盘上现在的插件：id 对着文件名、版本、没装上的原因。
    /// Plugins on disk: file, version and why not, by id.
    fn listed(&self) -> BTreeMap<String, (String, String, Option<SkipReason>)> {
        let all = self.shelf.list().unwrap();
        all.into_iter()
            .map(|info| {
                (
                    info.id.clone(),
                    (info.file(), info.version.clone(), info.state.skipped()),
                )
            })
            .collect()
    }

    /// 顶层的文件名，不要点开头的。 / Names at the top, without dotfiles.
    fn names(&self) -> Vec<String> {
        names(&self.shelf.plugins)
    }

    fn trash(&self) -> Vec<String> {
        names(&self.at(TRASH))
    }
}

fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut names: Vec<_> = entries
        .map(|entry| entry.file_name().into_string().unwrap())
        .filter(|name| !name.starts_with('.'))
        .collect();
    names.sort();
    names
}

fn manifest(id: &str, version: &str, more: &str) -> String {
    format!("id = '{id}'\nname = 'The {id}'\nversion = '{version}'\nabi = 1\n{more}")
}

fn library(id: &str) -> String {
    let name = libloading::library_filename(id);
    format!("lib/{}/{}", crate::TARGET, name.to_str().unwrap())
}

fn pack(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut zip = ZipWriter::new(io::Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, content) in files {
        zip.start_file(*name, options).unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn plugin(id: &str, version: &str, more: &str, extra: Files<'_>) -> Vec<u8> {
    let library = library(id);
    let mut files = vec![
        ("plugin.toml", manifest(id, version, more).into_bytes()),
        (library.as_str(), native(version)),
    ];
    files.extend(extra);
    pack(&files)
}

fn simple(id: &str, version: &str) -> Vec<u8> {
    plugin(id, version, "", Vec::new())
}

fn found(draft: &Draft) -> Layout {
    match draft.facts {
        Some(PluginFacts::Layout { found }) => {
            assert!(!draft.installable() && draft.detail.is_some());
            found
        }
        ref other => panic!("{other:?}"),
    }
}

#[test]
fn a_new_plugin_is_looked_at_and_then_installed() {
    let place = Place::new();
    let bytes = plugin(
        "shop",
        "1.2.0",
        "authors = ['A']\ndescription = 'Sells'",
        Vec::new(),
    );
    let path = place.receive(&bytes);
    let draft = place.shelf.inspect(&path).unwrap();
    assert_eq!(draft.problem, None, "{:?}", draft.detail);
    assert_eq!(
        (draft.id.as_str(), draft.name.as_str()),
        ("shop", "The shop")
    );
    assert_eq!(
        (draft.version.as_str(), draft.bytes),
        ("1.2.0", bytes.len() as u64)
    );
    assert_eq!(draft.targets, [crate::TARGET]);
    assert_eq!((draft.replaces.as_deref(), draft.downgrade), (None, false));
    assert_eq!(draft.sha256, file_digest(&path).unwrap());
    // 看一看不改任何东西。 / Looking changes nothing.
    assert!(place.names().is_empty());
    assert!(!place.root.path().join(CACHE_DIR).exists());

    let done = place.shelf.install(&path, &draft).unwrap();
    assert_eq!((done.version.as_str(), done.replaced), ("1.2.0", None));
    assert_eq!(place.names(), ["shop.zip"]);
    assert!(!path.exists() && place.trash().is_empty());
}

#[test]
fn an_update_keeps_the_old_package_data_and_switches() {
    let place = Place::new();
    // 自己拷进来的，文件名带着版本。 / Copied in by hand under a name with its version.
    fs::write(place.at("shop-1.9.0.zip"), simple("shop", "1.9.0")).unwrap();
    fs::create_dir(place.at("shop")).unwrap();
    fs::write(place.at("shop/config.toml"), "a = 1").unwrap();
    place.shelf.set_on("shop", false).unwrap();
    let newer = simple("shop", "1.10.0");
    let draft = place.draft(&newer);
    assert_eq!(
        (draft.replaces.as_deref(), draft.downgrade),
        (Some("1.9.0"), false)
    );
    let done = place.install(&newer).unwrap();
    assert_eq!(done.replaced.as_deref(), Some("1.9.0"));
    assert_eq!(place.names(), ["shop", "shop.off", "shop.zip"]);
    assert_eq!(
        place.listed()["shop"],
        (
            "shop.zip".into(),
            "1.10.0".into(),
            Some(SkipReason::TurnedOff)
        )
    );
    assert_eq!(fs::read(place.at("shop/config.toml")).unwrap(), b"a = 1");
    let kept = place.at(TRASH).join(&place.trash()[0]);
    assert_eq!(names(&kept), ["shop-1.9.0.zip"]);

    // 装回旧的也行，只是说一声。 / Going back is allowed, and pointed out.
    let older = simple("shop", "1.9.0");
    let draft = place.draft(&older);
    assert_eq!(
        (draft.replaces.as_deref(), draft.downgrade),
        (Some("1.10.0"), true)
    );
    assert!(draft.installable());
    place.install(&older).unwrap();
    assert_eq!(place.listed()["shop"].1, "1.9.0");
    // 同一个版本再装一次，不会把自己收走。 / The same package again does not clear itself away.
    let draft = place.draft(&older);
    assert!(!draft.downgrade && draft.replaces.as_deref() == Some("1.9.0"));
    place.install(&older).unwrap();
    assert_eq!(place.names(), ["shop", "shop.off", "shop.zip"]);
}

#[test]
fn a_name_in_other_case_is_the_same_place() {
    let place = Place::new();
    fs::write(place.at("SHOP.ZIP"), simple("shop", "1.0.0")).unwrap();
    assert_eq!(place.listed()["shop"].0, "SHOP.ZIP");
    place.install(&simple("shop", "1.1.0")).unwrap();
    assert_eq!(place.listed()["shop"].1, "1.1.0");
    assert_eq!(place.names().len(), 1);
}

#[test]
fn another_plugins_file_is_never_overwritten() {
    let place = Place::new();
    fs::write(place.at("shop.zip"), simple("economy", "1.0.0")).unwrap();
    place.install(&simple("shop", "1.0.0")).unwrap();
    let listed = place.listed();
    assert_eq!(listed["shop"].0, "shop-1.0.0.zip");
    assert_eq!(listed["economy"].0, "shop.zip");
    // 坏掉的 `shop.zip` 换掉。 / A broken one of its own name is replaced.
    let place = Place::new();
    fs::write(place.at("shop.zip"), "half a download").unwrap();
    let done = place.install(&simple("shop", "1.0.0")).unwrap();
    assert_eq!(
        (done.replaced, place.names()),
        (None, vec!["shop.zip".into()])
    );
}

/// 装到每一步都断电：旧的或者新的，总有一个能用。
/// Losing power at any step leaves either the old plugin or the new one working.
#[test]
fn a_failed_install_leaves_the_old_plugin_working() {
    let place = Place::new();
    place.install(&simple("shop", "1.0.0")).unwrap();
    let path = place.receive(&simple("shop", "2.0.0"));
    let draft = place.shelf.inspect(&path).unwrap();
    // `.trash` 建不出来，第一步就失败。 / `.trash` cannot be made, so the first step fails.
    fs::write(place.at(TRASH), "in the way").unwrap();
    assert!(matches!(
        place.shelf.install(&path, &draft),
        Err(ShelfError::Io(_))
    ));
    assert_eq!(place.listed()["shop"].1, "1.0.0");
    fs::remove_file(place.at(TRASH)).unwrap();
    // 旧的留了底，新的没换上来。 / The old one is kept aside and the new one never arrives.
    let gone = place.at(INCOMING).join("gone.zip");
    fs::rename(&path, &gone).unwrap();
    assert!(place.shelf.install(&path, &draft).is_err());
    assert_eq!(
        place.listed()["shop"],
        ("shop.zip".into(), "1.0.0".into(), None)
    );
    // 旧文件名不同、新的已经到位时断电：两份都在，用新的。
    // Under another name, with the new one in place already: both are there, the new one is used.
    fs::rename(place.at("shop.zip"), place.at("shop-1.0.0.zip")).unwrap();
    fs::rename(&gone, place.at("shop.zip")).unwrap();
    let all = place.shelf.list().unwrap();
    assert_eq!(
        (all[0].version.as_str(), &all[0].state),
        ("2.0.0", &PluginState::Ready)
    );
    assert_eq!(all[1].state.skipped(), Some(SkipReason::DuplicateId));
}

#[test]
fn a_package_swapped_after_the_look_is_refused() {
    let place = Place::new();
    let path = place.receive(&simple("shop", "1.0.0"));
    let draft = place.shelf.inspect(&path).unwrap();
    fs::write(&path, simple("shop", "6.6.6")).unwrap();
    assert!(matches!(
        place.shelf.install(&path, &draft),
        Err(ShelfError::PackageChanged)
    ));
    assert!(place.names().is_empty());
}

#[test]
fn hostile_packages_are_refused_before_anything_is_written() {
    let place = Place::new();
    for name in [
        "../outside",
        "datapack/../../outside",
        "/etc/passwd",
        "a//b",
        "a/./b",
        "a\\b",
        "C:/x",
        "datapack/a:stream",
        "line\nbreak",
        "PLUGIN.TOML",
        "plugin.toml/x",
    ] {
        let draft = place.draft(&plugin("shop", "1.0.0", "", vec![(name, vec![])]));
        assert_eq!(found(&draft), Layout::Unsafe, "{name:?}");
    }
    // 链接。 / A link.
    let mut zip = ZipWriter::new(io::Cursor::new(Vec::new()));
    zip.add_symlink("datapack", "/etc", SimpleFileOptions::default())
        .unwrap();
    let link = zip.finish().unwrap().into_inner();
    assert_eq!(found(&place.draft(&link)), Layout::Unsafe);
    // 完全同名的两个：打包工具不肯写，把名字改成一样的。
    // Two of exactly one name: no writer makes that, so patch the names to be equal.
    let mut twice = plugin(
        "shop",
        "1.0.0",
        "",
        vec![("plugin.tomk", b"id = 'x'".to_vec())],
    );
    let at: Vec<_> = twice
        .windows(11)
        .enumerate()
        .filter(|(_, name)| *name == b"plugin.tomk")
        .map(|(at, _)| at)
        .collect();
    assert_eq!(at.len(), 2);
    at.iter().for_each(|at| twice[at + 10] = b'l');
    assert_eq!(found(&place.draft(&twice)), Layout::Unsafe);
    assert!(place.names().is_empty());
    assert_eq!(names(place.root.path()), ["plugins"]);
}

#[test]
fn bombs_are_refused_without_unpacking_them() {
    let place = Place::new();
    // 256 MiB 多一点的零，压缩后几百 KB。 / A little over 256 MiB of zeros, well under 1 MB packed.
    let zeros = vec![0; 65 << 20];
    let names = ["datapack/a", "datapack/b", "datapack/c", "datapack/d"];
    let bomb = plugin(
        "shop",
        "1.0.0",
        "",
        names.map(|name| (name, zeros.clone())).into(),
    );
    assert!(bomb.len() < 1 << 20);
    assert_eq!(found(&place.draft(&bomb)), Layout::Huge);
    let library = library("shop");
    let bomb = pack(&[
        ("plugin.toml", manifest("shop", "1.0.0", "").into_bytes()),
        (&library, vec![0; (128 << 20) + 1]),
    ]);
    assert_eq!(found(&place.draft(&bomb)), Layout::Huge);
    // 说得小、其实很大：照说的大小读，多一个字节就停。
    // It says small and is large: reading stops one byte past what it says.
    let mut liar = pack(&[
        ("plugin.toml", manifest("shop", "1.0.0", "").into_bytes()),
        (&library, vec![0; 32 << 20]),
    ]);
    let size = (32u32 << 20).to_le_bytes();
    let mut patched = 0;
    for at in 0..liar.len() - 46 {
        // 大小在每个文件前面和目录里各写了一遍。 / Written before each file and in the directory.
        let field = match &liar[at..at + 4] {
            b"PK\x03\x04" => at + 22,
            b"PK\x01\x02" => at + 24,
            _ => continue,
        };
        if liar[field..field + 4] == size {
            liar[field..field + 4].copy_from_slice(&100u32.to_le_bytes());
            patched += 1;
        }
    }
    assert_eq!(patched, 2);
    assert_eq!(found(&place.draft(&liar)), Layout::Damaged);

    // 文件太多，还有数目写成几十亿的。 / Too many files, and a count in the billions.
    let many: Vec<String> = (0..5000).map(|i| format!("x/{i}")).collect();
    let many = plugin(
        "shop",
        "1.0.0",
        "",
        many.iter().map(|n| (n.as_str(), vec![])).collect(),
    );
    assert_eq!(found(&place.draft(&many)), Layout::Huge);
    let mut far = simple("shop", "1.0.0");
    let end = far.len() - 22;
    assert!(far[end..].starts_with(b"PK\x05\x06"));
    far[end + 16..end + 20].fill(0xff);
    assert_eq!(found(&place.draft(&far)), Layout::Huge);
}

#[test]
fn what_is_not_a_plugin_package_says_what_it_is() {
    let place = Place::new();
    let whole = simple("shop", "1.0.0");
    assert_eq!(found(&place.draft(b"")), Layout::Nothing);
    assert_eq!(found(&place.draft(b"<html>404</html>")), Layout::Nothing);
    assert_eq!(
        found(&place.draft(&whole[..whole.len() / 2])),
        Layout::Nothing
    );
    assert_eq!(
        found(&place.draft(&pack(&[("readme", vec![])]))),
        Layout::Nothing
    );
    let bundle = pack(&[("shop.zip", whole.clone()), ("jobs.zip", whole)]);
    assert_eq!(found(&place.draft(&bundle)), Layout::Bundle);
    let folder = pack(&[(
        "shop/plugin.toml",
        manifest("shop", "1.0.0", "").into_bytes(),
    )]);
    assert_eq!(found(&place.draft(&folder)), Layout::Folder);

    let facts = |bytes: &[u8]| place.draft(bytes).facts.unwrap();
    assert_eq!(
        facts(&simple("shop", "1.0")),
        PluginFacts::Manifest {
            line: Some(3),
            key: Some("version".into())
        }
    );
    for id in ["Shop", "../x", ""] {
        let named = PluginFacts::Manifest {
            line: None,
            key: Some("id".into()),
        };
        assert_eq!(facts(&simple(id, "1.0.0")), named, "{id}");
    }
    let toml = |text: &str| {
        (
            "plugin.toml",
            text.replace("abi = 1", "abi = 2").into_bytes(),
        )
    };
    let next = pack(&[toml(&manifest("shop", "1.0.0", ""))]);
    let PluginFacts::Abi { needs, .. } = facts(&next) else {
        panic!()
    };
    assert_eq!(needs, "2");
    let text = manifest("shop", "1.0.0", "").into_bytes();
    let foreign = pack(&[
        ("plugin.toml", text.clone()),
        ("lib/other/libshop.so", vec![]),
    ]);
    assert_eq!(
        facts(&foreign),
        PluginFacts::MissingLibrary {
            wanted: crate::TARGET.into(),
            has: vec!["other".into()]
        }
    );
    let library = library("shop");
    let empty = pack(&[("plugin.toml", text), (&library, b"not a library".to_vec())]);
    assert_eq!(
        facts(&empty),
        PluginFacts::BadLibrary {
            why: BadLibrary::System,
            found: String::new()
        }
    );
}

#[test]
fn a_plugin_may_come_before_what_it_needs() {
    let place = Place::new();
    let jobs = plugin(
        "jobs",
        "1.0.0",
        "[dependencies]\neconomy = '>=2'\nvault = '*'",
        vec![],
    );
    place.install(&simple("economy", "1.4.0")).unwrap();
    let draft = place.draft(&jobs);
    assert_eq!(draft.problem, Some(SkipReason::Dependency));
    assert_eq!(draft.missing, ["economy", "vault"]);
    let needs = |facts: &Option<PluginFacts>| match facts {
        Some(PluginFacts::Dependency { needs }) => needs
            .iter()
            .map(|need| (need.id.clone(), need.installed.clone(), need.off))
            .collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    let old = ("economy".to_owned(), Some("1.4.0".to_owned()), false);
    let vault = ("vault".to_owned(), None, false);
    assert_eq!(needs(&draft.facts), [old.clone(), vault.clone()]);
    place.install(&jobs).unwrap();
    let all = place.shelf.list().unwrap();
    let jobs = all.iter().find(|info| info.id == "jobs").unwrap();
    assert_eq!(needs(&jobs.facts), [old, vault.clone()]);
    // 前置被关掉了也说得出来。 / So can one that was turned off.
    place.install(&simple("economy", "2.0.0")).unwrap();
    place.shelf.set_on("economy", false).unwrap();
    let all = place.shelf.list().unwrap();
    let jobs = all.iter().find(|info| info.id == "jobs").unwrap();
    let off = ("economy".to_owned(), Some("2.0.0".to_owned()), true);
    assert_eq!(needs(&jobs.facts), [off, vault]);
}

#[test]
fn a_loose_plugin_is_not_replaced_until_it_is_removed() {
    let place = Place::new();
    place.loose("shop", "1.0.0");
    fs::write(place.at("shop/config.toml"), "a = 1").unwrap();
    let bytes = simple("shop", "2.0.0");
    let path = place.receive(&bytes);
    let mut draft = place.shelf.inspect(&path).unwrap();
    assert_eq!(draft.problem, Some(SkipReason::DuplicateId));
    assert_eq!(draft.replaces.as_deref(), Some("1.0.0"));
    draft.problem = None;
    assert!(matches!(
        place.shelf.install(&path, &draft),
        Err(ShelfError::Loose)
    ));

    // 在跑的时候删，留到下次开服；新的包可以先放进来。
    // Removed while running, it waits for the next start, and a new package may come already.
    place.shelf.remove("shop", true, true).unwrap();
    assert!(place.at("shop/plugin.toml").exists() && place.listed().is_empty());
    place.install(&bytes).unwrap();
    assert_eq!(place.listed()["shop"].0, "shop.zip");
    place.shelf.settle();
    assert_eq!(place.names(), ["shop", "shop.zip"]);
    assert_eq!(names(&place.at("shop")), ["config.toml"]);
    assert_eq!(place.listed()["shop"].1, "2.0.0");
}

#[test]
fn removing_moves_things_aside_now_or_at_the_next_start() {
    let place = Place::new();
    let give_data = || {
        fs::create_dir_all(place.at("shop")).unwrap();
        fs::write(place.at("shop/data.bin"), "x").unwrap();
        fs::create_dir_all(place.at("other")).unwrap();
    };
    // 停着，数据留下。 / Stopped, data stays.
    place.install(&simple("shop", "1.0.0")).unwrap();
    give_data();
    let removed = place.shelf.remove("shop.zip", true, false).unwrap();
    assert_eq!(
        (removed.id.as_str(), removed.version.as_str()),
        ("shop", "1.0.0")
    );
    assert_eq!(place.names(), ["other", "shop"]);
    // 停着，数据一起。 / Stopped, with its data.
    place.install(&simple("shop", "1.0.0")).unwrap();
    place.shelf.remove("shop.zip", false, false).unwrap();
    assert_eq!(place.names(), ["other"]);
    // 在跑：包当场拿走，数据等下次开服。 / Running: the package now, the data at the next start.
    place.install(&simple("shop", "1.0.0")).unwrap();
    give_data();
    place.shelf.remove("shop.zip", false, true).unwrap();
    assert_eq!(place.names(), ["other", "shop", "shop.remove"]);
    // 没重启又装回来：新的包不会被删，旧数据照删。
    // Installed again before that: the new package stays and the old data still goes.
    place.install(&simple("shop", "1.1.0")).unwrap();
    place.shelf.settle();
    assert_eq!(place.names(), ["other", "shop.zip"]);

    // 自己放的 `.remove`。 / A `.remove` made by hand.
    fs::write(place.at("shop.remove"), "").unwrap();
    assert!(place.listed().is_empty());
    place.shelf.settle();
    assert_eq!(place.names(), ["other"]);
    // 没有这个文件、拿路径来的，都不认。 / Unknown names and paths are not taken.
    for file in ["shop.zip", "../plugins/x.zip", "", "other", ".trash"] {
        let refused = place.shelf.remove(file, false, false);
        assert!(matches!(refused, Err(ShelfError::NotFound)), "{file}");
    }
}

#[test]
fn removing_a_spare_copy_leaves_the_plugin_and_its_data() {
    let place = Place::new();
    fs::write(place.at("shop-1.0.0.zip"), simple("shop", "1.0.0")).unwrap();
    fs::write(place.at("shop-2.0.0.zip"), simple("shop", "2.0.0")).unwrap();
    fs::create_dir(place.at("shop")).unwrap();
    fs::write(place.at("shop.off"), "").unwrap();
    place.shelf.remove("shop-1.0.0.zip", false, true).unwrap();
    assert_eq!(place.names(), ["shop", "shop-2.0.0.zip", "shop.off"]);
    // 坏包没有版本，也删得掉。 / A broken package has no version and can go as well.
    fs::write(place.at("Bad (1).zip"), "x").unwrap();
    place.shelf.remove("Bad (1).zip", false, true).unwrap();
    assert_eq!(place.names(), ["shop", "shop-2.0.0.zip", "shop.off"]);
}

#[cfg(unix)]
#[test]
fn a_linked_project_is_let_go_of_and_not_emptied() {
    let place = Place::new();
    place.loose("shop", "1.0.0");
    let project = place.root.path().join("project");
    fs::rename(place.at("shop"), &project).unwrap();
    std::os::unix::fs::symlink(&project, place.at("shop")).unwrap();
    assert_eq!(place.listed()["shop"].1, "1.0.0");
    place.shelf.remove("shop", false, true).unwrap();
    place.shelf.settle();
    assert!(place.names().is_empty());
    assert_eq!(names(&project), ["lib", "plugin.toml"]);
}

#[test]
fn turning_off_is_a_file_anyone_can_make() {
    let place = Place::new();
    place.install(&simple("shop", "1.0.0")).unwrap();
    place.shelf.set_on("shop", false).unwrap();
    place.shelf.set_on("shop", false).unwrap();
    assert_eq!(place.listed()["shop"].2, Some(SkipReason::TurnedOff));
    let loaded = crate::discover_all(&place.shelf.plugins)
        .report
        .unwrap()
        .snapshot();
    assert_eq!(loaded[0].state.skipped(), Some(SkipReason::TurnedOff));
    assert!(!place.root.path().join(CACHE_DIR).exists());
    place.shelf.set_on("shop", true).unwrap();
    assert_eq!(place.listed()["shop"].2, None);
    for id in ["other", "../shop", ""] {
        assert!(
            matches!(place.shelf.set_on(id, false), Err(ShelfError::NotFound)),
            "{id}"
        );
    }
    // 删掉再装回来是开着的。 / Removed and installed again, it is on.
    place.shelf.set_on("shop", false).unwrap();
    place.shelf.remove("shop.zip", true, false).unwrap();
    fs::write(place.at("shop.off"), "").unwrap();
    place.install(&simple("shop", "1.0.0")).unwrap();
    assert_eq!(place.listed()["shop"].2, None);
}

#[test]
fn differences_come_from_comparing_with_the_disk() {
    let place = Place::new();
    let put = |id: &str, version: &str| {
        fs::write(place.at(&format!("{id}.zip")), simple(id, version)).unwrap();
    };
    for id in ["same", "updated", "removed", "stopped", "started", "back"] {
        put(id, "1.0.0");
    }
    place.shelf.set_on("started", false).unwrap();
    let running = place.shelf.list().unwrap();
    let now = || {
        let disk = place.shelf.list().unwrap();
        pending(running.clone(), disk)
            .into_iter()
            .filter_map(|one| Some((one.info.id, (one.pending?, one.next))))
            .collect::<BTreeMap<_, _>>()
    };
    assert!(now().is_empty());
    put("updated", "1.1.0");
    put("new", "1.0.0");
    put("back", "3.0.0");
    fs::remove_file(place.at("removed.zip")).unwrap();
    place.shelf.set_on("stopped", false).unwrap();
    place.shelf.set_on("started", true).unwrap();
    let mut expected = BTreeMap::from([
        (
            "updated".to_owned(),
            (Pending::Update, Some("1.1.0".to_owned())),
        ),
        (
            "back".to_owned(),
            (Pending::Update, Some("3.0.0".to_owned())),
        ),
        ("new".to_owned(), (Pending::Install, None)),
        ("removed".to_owned(), (Pending::Remove, None)),
        ("stopped".to_owned(), (Pending::Off, None)),
        ("started".to_owned(), (Pending::On, None)),
    ]);
    assert_eq!(now(), expected);
    // 换回原来的就什么也没变。 / Putting the old one back means no change at all.
    put("back", "1.0.0");
    expected.remove("back");
    assert_eq!(now(), expected);
}

#[test]
fn old_leftovers_are_cleared_and_recent_ones_kept() {
    let place = Place::new();
    let received = place.receive(b"x");
    let stale = place.receive(b"y");
    let past = SystemTime::now() - KEEP_INCOMING * 2;
    let file = fs::OpenOptions::new().write(true).open(&stale).unwrap();
    file.set_modified(past).unwrap();
    drop(file);
    fs::create_dir(place.at(TRASH)).unwrap();
    let day = 24 * 60 * 60 * 1000;
    let recent = format!("shop-1.0.0-{}", now_ms() - 29 * day);
    let old = format!("shop-1.0.0-{}", now_ms() - 31 * day);
    for name in [&recent, &old, "mine"] {
        fs::create_dir(place.at(TRASH).join(name)).unwrap();
    }
    place.shelf.settle();
    assert!(received.exists() && !stale.exists());
    assert_eq!(place.trash(), ["mine", &recent]);
}

#[test]
fn misplaced_things_are_pointed_out() {
    let place = Place::new();
    place.install(&simple("shop", "1.0.0")).unwrap();
    for folder in ["shop", "unpacked/shop", "data"] {
        fs::create_dir_all(place.at(folder)).unwrap();
    }
    fs::write(place.at("unpacked/shop/plugin.toml"), "").unwrap();
    for file in ["EssentialsX.JAR", "libfoo.so", "notes.txt"] {
        fs::write(place.at(file), "").unwrap();
    }
    let strays = place.shelf.strays();
    let strays: Vec<_> = strays.iter().map(|s| (s.file.as_str(), s.why)).collect();
    assert_eq!(
        strays,
        [
            ("EssentialsX.JAR", StrayKind::Bukkit),
            ("libfoo.so", StrayKind::Library),
            ("unpacked", StrayKind::Folder),
        ]
    );
}

/// 散装的库从缓存里打开：换了内容就是另一个路径，删得掉，也不会还跑旧的。
/// Loose libraries open from the cache, so new content has a new path and the original is free.
#[test]
fn loose_libraries_are_opened_from_the_cache() {
    let place = Place::new();
    let opened = || {
        let found = crate::manifest::find(&place.shelf.plugins, false).candidates;
        found[0].library.clone()
    };
    place.loose("shop", "1.0.0");
    let first = opened();
    let cache = place.root.path().join(CACHE_DIR);
    assert_eq!(
        (first.parent(), opened()),
        (Some(cache.as_path()), first.clone())
    );
    place.loose("shop", "1.0.1");
    let second = opened();
    assert_ne!(first, second);
    assert_eq!(fs::read(&second).unwrap(), native("1.0.1"));
    // 缓存里那份坏了就重放一份。 / A damaged copy is put right.
    fs::write(&second, "x").unwrap();
    assert_eq!(fs::read(opened()).unwrap(), native("1.0.1"));

    // 没用到的旧库隔天清掉，在用的多旧都留着。
    // Unused ones go after a day; the one in use stays however old it is.
    for path in [&first, &second] {
        let file = fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(2 * 24 * 60 * 60))
            .unwrap();
    }
    fs::write(cache.join("someone-elses"), "").unwrap();
    crate::manifest::package::tidy_cache(&place.shelf.plugins, std::slice::from_ref(&second));
    assert!(!first.exists() && second.exists() && cache.join("someone-elses").exists());
}

struct Config(Place);

impl Config {
    fn new() -> Self {
        let place = Place::new();
        fs::create_dir_all(place.at("shop/lang")).unwrap();
        fs::write(place.at("shop/config.toml"), "# note\nkey = 'secret'\n").unwrap();
        Self(place)
    }

    fn edit(&self, name: &str, text: &str) -> Outcome<String> {
        let (_, hash) = self.0.shelf.read("shop", name)?;
        self.0.shelf.write("shop", name, text, &hash)
    }

    fn bytes(&self, name: &str) -> Vec<u8> {
        fs::read(self.0.at("shop").join(name)).unwrap()
    }
}

#[test]
fn only_a_plugins_own_config_is_listed_and_editable() {
    let config = Config::new();
    let place = &config.0;
    for (name, text) in [
        ("plugin.toml", ""),
        ("lang/zh.json", "{}"),
        ("lang/deep/a.yml", ""),
        ("lang/deep/er/b.yml", ""),
        ("lib/x/c.toml", ""),
        ("datapack/pack.json", ""),
        (".hidden/d.toml", ""),
        (".secret.toml", ""),
        ("players.db", ""),
        ("big.json", &" ".repeat(MAX_CONFIG_BYTES as usize + 1)),
    ] {
        let path = place.at("shop").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let files = place.shelf.files("shop").unwrap();
    let files: Vec<_> = files
        .iter()
        .map(|f| (f.name.as_str(), f.editable))
        .collect();
    assert_eq!(
        files,
        [
            ("config.toml", true),
            ("lang/zh.json", true),
            ("lang/deep/a.yml", true),
            ("big.json", false),
            ("players.db", false),
        ]
    );
    let read = |id: &str, name: &str| place.shelf.read(id, name);
    assert!(read("shop", "lang/zh.json").is_ok());
    assert!(matches!(
        read("shop", "big.json"),
        Err(ShelfError::TooLarge)
    ));
    assert!(matches!(
        read("shop", "players.db"),
        Err(ShelfError::NotEditable)
    ));
    for name in [
        "plugin.toml",
        "PLUGIN.TOML",
        "../shop/config.toml",
        "./config.toml",
        "lang/../config.toml",
        "lang//zh.json",
        "lang\\zh.json",
        "config.toml.",
        "/etc/hosts",
        "",
    ] {
        assert!(
            matches!(read("shop", name), Err(ShelfError::NotFound)),
            "{name}"
        );
    }
    for id in ["..", "../shop", ".trash", ""] {
        assert!(
            matches!(place.shelf.files(id), Err(ShelfError::NotFound)),
            "{id}"
        );
    }
    assert!(place.shelf.files("not_yet").unwrap().is_empty());
}

#[cfg(unix)]
#[test]
fn links_lead_nowhere() {
    use std::os::unix::fs::symlink;
    let config = Config::new();
    let place = &config.0;
    let outside = place.root.path().join("server.toml");
    fs::write(&outside, "x = 1").unwrap();
    symlink(&outside, place.at("shop/link.toml")).unwrap();
    symlink(place.root.path(), place.at("shop/up")).unwrap();
    symlink(place.at("shop"), place.at("alias")).unwrap();
    let files = place.shelf.files("shop").unwrap();
    assert_eq!(files.len(), 1, "{files:?}");
    for name in ["link.toml", "up/server.toml"] {
        assert!(matches!(
            place.shelf.read("shop", name),
            Err(ShelfError::NotFound)
        ));
    }
    assert!(matches!(
        place.shelf.files("alias"),
        Err(ShelfError::NotEditable)
    ));
    // 读过以后才换成链接，也写不出去。 / Swapped for a link after it was read, it leads nowhere.
    let (_, hash) = place.shelf.read("shop", "config.toml").unwrap();
    fs::remove_file(place.at("shop/config.toml")).unwrap();
    symlink(&outside, place.at("shop/config.toml")).unwrap();
    assert!(
        place
            .shelf
            .write("shop", "config.toml", "x = 2", &hash)
            .is_err()
    );
    assert_eq!(fs::read(&outside).unwrap(), b"x = 1");
}

#[test]
fn saving_keeps_the_form_of_the_file() {
    let config = Config::new();
    let path = config.0.at("shop/config.toml");
    fs::write(&path, "\u{feff}# note\r\nkey = 'a'\r\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    }
    let (text, _) = config.0.shelf.read("shop", "config.toml").unwrap();
    assert!(text.starts_with("# note"));
    let hash = config.edit("config.toml", "# note\nkey = 'b'\n").unwrap();
    assert_eq!(
        config.bytes("config.toml"),
        "\u{feff}# note\r\nkey = 'b'\r\n".as_bytes()
    );
    assert_eq!(config.0.shelf.read("shop", "config.toml").unwrap().1, hash);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o640);
    }
    let left = fs::read_dir(config.0.at("shop")).unwrap().count();
    assert_eq!(left, 2, "no temporary file is left behind");
}

#[test]
fn mistakes_and_clashes_save_nothing() {
    let config = Config::new();
    let before = config.bytes("config.toml");
    let line = |outcome: Outcome<String>| match outcome {
        Err(ShelfError::Invalid { line, .. }) => line,
        other => panic!("{other:?}"),
    };
    assert_eq!(line(config.edit("config.toml", "a = 1\nb = \n")), Some(2));
    fs::write(config.0.at("shop/a.json"), "{}").unwrap();
    assert_eq!(line(config.edit("a.json", "{\n\"a\": 1,\n}")), Some(3));
    fs::write(config.0.at("shop/a.properties"), "").unwrap();
    assert_eq!(
        line(config.edit("a.properties", "# \\u\na=\\\\u\nb=\\u12")),
        Some(3)
    );
    config.edit("a.properties", "a=\\u4f60 b").unwrap();
    let long = format!("a = '{}'", "x".repeat(MAX_CONFIG_BYTES as usize));
    assert!(matches!(
        config.edit("config.toml", &long),
        Err(ShelfError::TooLarge)
    ));

    let (_, seen) = config.0.shelf.read("shop", "config.toml").unwrap();
    fs::write(config.0.at("shop/config.toml"), "key = 'plugin'").unwrap();
    let late = config
        .0
        .shelf
        .write("shop", "config.toml", "key = 'mine'", &seen);
    assert!(matches!(late, Err(ShelfError::Changed)));
    assert_eq!(config.bytes("config.toml"), b"key = 'plugin'");
    assert_ne!(before, b"key = 'plugin'");
}
