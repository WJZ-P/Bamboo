use super::*;
use std::io::Write as _;

struct Folder(tempfile::TempDir);

impl Folder {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }
    fn zip(&self, name: &str, files: &[(&str, &str)]) -> &Self {
        let mut zip = zip::ZipWriter::new(fs::File::create(self.0.path().join(name)).unwrap());
        for (name, text) in files {
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file(*name, options).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        self
    }
    fn plugin(&self, name: &str, manifest: &str, target: &str) -> &Self {
        let id = name.trim_end_matches(".zip");
        let library = libloading::library_filename(id);
        let library = format!("lib/{target}/{}", library.to_str().unwrap());
        self.zip(name, &[("plugin.toml", manifest), (&library, "junk")])
    }
    fn file(&self, name: &str) -> &Self {
        fs::write(self.0.path().join(name), "junk").unwrap();
        self
    }
    fn rows(&self) -> Vec<Row> {
        crate::discover_all(self.0.path()).hooks.unwrap().rows()
    }
    /// 只有一个包时它的说明。 / The trouble of the only package.
    fn only(&self) -> Trouble {
        let mut rows = self.rows();
        assert_eq!(rows.len(), 1, "{rows:?}");
        rows.remove(0).trouble.unwrap()
    }
}

fn manifest(id: &str, more: &str) -> String {
    format!("id = '{id}'\nname = '{id}'\nversion = '1.0.0'\n{more}")
}

#[test]
fn packages_put_in_the_wrong_way_are_told_apart() {
    let other = |files: &[(&str, &str)]| Folder::new().zip("a.zip", files).only();
    let bundle = other(&[("bamboo_lands.zip", ""), ("SHA256SUMS", "")]);
    assert_eq!(bundle.what.zh, "这是几个插件的合集，不是一个插件");
    let folder = other(&[("shop/plugin.toml", ""), ("shop/lib/x/a.so", "")]);
    assert!(folder.what.en.contains("one extra folder"), "{folder:?}");
    let source = other(&[("shop-main/src/lib.rs", "")]);
    assert!(source.what.zh.contains("里面没有 plugin.toml"));
    let cut = Folder::new().file("a.zip").only();
    assert!(cut.remedy.zh.contains("重新下载"), "{cut:?}");
    let odd = Folder::new()
        .plugin("shop.zip", &manifest("My-Shop", "abi = 1"), crate::TARGET)
        .only();
    assert!(odd.what.zh.contains("My-Shop"), "{odd:?}");
    // zip 叫什么都行，毛病只在里面的假库。 / A zip may have any name; only its junk library is wrong.
    let renamed = Folder::new();
    let library = libloading::library_filename("shop");
    let library = format!("lib/{}/{}", crate::TARGET, library.to_str().unwrap());
    let text = manifest("shop", "abi = 1");
    renamed.zip(
        "shop (1).ZIP",
        &[("plugin.toml", &text), (&library, "junk")],
    );
    assert_eq!(renamed.only().what.zh, "系统打不开它的程序");
}

#[test]
fn mistakes_in_the_manifest_name_their_line() {
    let of = |text: &str| {
        Folder::new()
            .plugin("a.zip", text, crate::TARGET)
            .only()
            .what
    };
    assert_eq!(
        of("id = 'a'\nname = 'a'\nversion = '1.0'\nabi = 1").zh,
        "plugin.toml 第 3 行：version 要写成三段，例如 \"1.0.0\""
    );
    assert_eq!(
        of("id = 'a'\nname = 'a'\nversion = '1.0.0'\nabi = 'one'").en,
        "plugin.toml line 4: abi is not valid"
    );
    assert_eq!(
        of("id = 'a'\nversion = '1.0.0'\nabi = 1").zh,
        "plugin.toml 里少了 name"
    );
}

#[test]
fn platforms_and_interfaces_are_named_as_owners_know_them() {
    let foreign = Folder::new()
        .plugin("a.zip", &manifest("a", "abi = 1"), "riscv64-other-plan9")
        .only();
    let here = platform(crate::TARGET);
    assert!(
        foreign.what.zh.ends_with(&format!("没有 {here}")),
        "{foreign:?}"
    );
    assert!(foreign.what.en.contains("riscv64-other-plan9"));
    assert_eq!(platform("x86_64-unknown-linux-gnu"), "Linux x86_64");
    assert_eq!(platform("aarch64-apple-darwin"), "macOS arm64");
    // 服务端只认 msvc 那个目录；两个都叫 Windows 就成了「有 Windows，没有 Windows」。
    // The server only looks for msvc. Calling both Windows would read "it has Windows, not Windows".
    assert_eq!(platform("x86_64-pc-windows-gnu"), "Windows (GNU) x86_64");
    assert_eq!(platform("x86_64-pc-windows-msvc"), "Windows x86_64");
    let next = Folder::new()
        .plugin("a.zip", &manifest("a", "abi = 2"), crate::TARGET)
        .only();
    assert!(
        next.what
            .zh
            .starts_with("它要的插件接口是 2.x，这个服务端是 1.")
    );
    assert!(next.remedy.en.starts_with("Update the server"));
}

#[test]
fn dependencies_say_what_is_missing_old_or_broken() {
    let folder = Folder::new();
    let needs = "abi = 1\n[dependencies]\n";
    folder
        .plugin(
            "shop.zip",
            &manifest("shop", &format!("{needs}vault = '>=2'")),
            crate::TARGET,
        )
        .plugin(
            "jobs.zip",
            &manifest("jobs", &format!("{needs}bank = '>=2'")),
            crate::TARGET,
        )
        .plugin("bank.zip", &manifest("bank", "abi = 1"), crate::TARGET)
        .plugin(
            "land.zip",
            &manifest("land", &format!("{needs}bank = '*'")),
            crate::TARGET,
        );
    let rows = folder.rows();
    let of = |id: &str| {
        let row = rows.iter().find(|row| row.name == format!("{id} 1.0.0"));
        row.unwrap().trouble.clone().unwrap()
    };
    assert_eq!(of("shop").what.zh, "缺前置插件 vault（要 >=2）");
    assert_eq!(
        of("shop").remedy.en,
        "Put vault into plugins/ too and restart"
    );
    assert_eq!(of("jobs").what.en, "bank is version 1.0.0, it needs >=2");
    // `bank` 的库是假的，打不开。 / The library of `bank` is junk and cannot be opened.
    assert_eq!(of("bank").what.zh, "系统打不开它的程序");
    assert_eq!(of("land").what.zh, "前置插件 bank 自己没装上");
    let (words, bad) = summary(&rows);
    assert!(bad);
    assert!(
        words.zh.starts_with("插件：4 个里有 4 个没装上："),
        "{words:?}"
    );
    assert!(
        words
            .zh
            .contains("shop 1.0.0（缺前置插件 vault（要 >=2））")
    );
}

#[test]
fn copies_of_one_plugin_name_each_other() {
    let folder = Folder::new();
    let text = manifest("shop", "abi = 1");
    folder
        .plugin("shop.zip", &text, crate::TARGET)
        .plugin("shop-old.zip", &text, crate::TARGET);
    let rows = folder.rows();
    assert_eq!(rows.len(), 2);
    let whole: String = rows
        .iter()
        .map(|r| r.trouble.as_ref().unwrap().whole().zh)
        .collect();
    assert!(whole.contains("另外的是：shop.zip") && whole.contains("另外的是：shop-old.zip"));
}

#[test]
fn an_older_copy_names_the_newer_one() {
    let folder = Folder::new();
    let newer = manifest("shop", "abi = 2").replace("1.0.0", "2.0.0");
    folder
        .plugin("shop.zip", &manifest("shop", "abi = 1"), crate::TARGET)
        .plugin("shop-new.zip", &newer, crate::TARGET);
    let rows = folder.rows();
    let old = rows.iter().find(|row| row.name == "shop 1.0.0").unwrap();
    let words = &old.trouble.as_ref().unwrap().what;
    assert!(words.zh.contains("shop-new.zip（2.0.0）"), "{words:?}");
}

/// 服主自己关掉的有说法，但不算没装上；靠它的插件说得出它关着。
/// One the owner turned off is explained without counting as a failure, and those that need it say
/// that it is off.
#[test]
fn a_plugin_turned_off_is_no_failure() {
    let folder = Folder::new();
    folder
        .plugin("bank.zip", &manifest("bank", "abi = 1"), crate::TARGET)
        .file("bank.off");
    let rows = folder.rows();
    assert_eq!(rows[0].standing, Standing::TurnedOff);
    let trouble = rows[0].trouble.as_ref().unwrap();
    assert_eq!(
        trouble.whole().zh,
        "你把它关掉了。想再用就删掉 plugins/bank.off，再重启。"
    );
    let (words, bad) = summary(&rows);
    assert_eq!(
        (words.zh.as_str(), bad),
        ("插件：关着 1 个：bank 1.0.0", false)
    );

    let needs = manifest("shop", "abi = 1\n[dependencies]\nbank = '*'");
    folder.plugin("shop.zip", &needs, crate::TARGET);
    let rows = folder.rows();
    let shop = rows.iter().find(|row| row.name == "shop 1.0.0").unwrap();
    let trouble = shop.trouble.as_ref().unwrap();
    assert_eq!(trouble.what.zh, "前置插件 bank 关着");
    assert!(trouble.remedy.en.contains("plugins/bank.off"));
    let (words, bad) = summary(&rows);
    assert!(bad && words.zh.starts_with("插件：1 个里有 1 个没装上：shop"));
    assert!(
        words
            .en
            .contains(". 1 turned off: bank 1.0.0. Type plugins"),
        "{words:?}"
    );
}

#[test]
fn things_that_are_no_plugins_are_not_passed_over_in_silence() {
    let folder = Folder::new();
    folder
        .file("EssentialsX.jar")
        .file("libshop.so")
        .file("greeter.wasm")
        .file("notes.txt");
    let inner = folder.0.path().join("unpacked/shop");
    fs::create_dir_all(&inner).unwrap();
    fs::write(inner.join("plugin.toml"), "").unwrap();
    fs::create_dir_all(folder.0.path().join("data_only")).unwrap();
    // 一个包都没有，也要有命令说得出为什么。 / Without a package the command still exists to say why.
    let found = crate::discover_all(folder.0.path());
    assert!(found.hooks.unwrap().plugins().is_empty());
    let report = found.report.unwrap();
    assert!(report.rows().is_empty());
    let files: Vec<_> = report.strays().iter().map(|s| s.file.as_str()).collect();
    assert_eq!(
        files,
        ["EssentialsX.jar", "greeter.wasm", "libshop.so", "unpacked"]
    );
    assert!(
        report.strays()[3]
            .trouble
            .remedy
            .zh
            .contains("里面的 shop 文件夹")
    );
}

#[test]
fn load_errors_and_stops_are_put_in_plain_words() {
    let info = |detail: &str| {
        PluginInfo::from_manifest(
            None,
            "shop",
            PluginSource::Directory {
                path: "/none/shop".into(),
            },
            PluginState::Skipped {
                reason: SkipReason::LoadFailed,
                detail: detail.into(),
            },
        )
    };
    let of = |detail: &str| trouble(&info(detail), &[]).unwrap();
    let old = of(
        "libshop.so: /lib/x86_64-linux-gnu/libc.so.6: version `GLIBC_2.39' not found (required by libshop.so)",
    );
    assert_eq!(old.what.zh, "它要 glibc 2.39，这个系统的比它旧");
    let config = of("on_load returned INVALID").whole();
    assert!(config.zh.contains("plugins/shop/"), "{config:?}");
    assert!(of("on_load returned PANICKED").what.en.contains("crashed"));
    assert!(
        of("dlsym(0x1, bamboo_plugin_v1): symbol not found")
            .what
            .zh
            .contains("找不到入口")
    );
    let panic = stopped("shop", "command panicked");
    assert_eq!(panic.what.zh, "它在执行命令时崩溃，已经停用");
    assert!(
        stopped(
            "shop",
            "on_enable returned INVALID (last failed host call: x)"
        )
        .what
        .en
        .contains("could not start")
    );
    assert!(
        stopped("shop", "BlockBreak panicked")
            .what
            .zh
            .contains("处理 BlockBreak 时")
    );
    assert_eq!(panic.what.for_language("zh_tw"), panic.what.zh);
    assert_eq!(panic.what.for_language("de_de"), panic.what.en);
}
