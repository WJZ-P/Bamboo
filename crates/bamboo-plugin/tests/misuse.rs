//! 常见的写错要编译不过，而且报出来的话看得懂。每条写错的都配一条写对的，免得因为别的原因编译不过。
//!
//! Common mistakes must not compile, with an error that explains itself. Each comes with the right
//! way to write it, so nothing passes here by failing for another reason.
use std::{
    collections::BTreeSet,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

struct Case {
    wrong: &'static str,
    right: &'static str,
    /// 报错里要有的话。 / What the error has to say.
    says: &'static [&'static str],
}
const CASES: &[Case] = &[
    // 忘了注册。 / Forgotten registration.
    Case {
        wrong: r#"app.command(cmd("dice").arg(arg::int("sides")));"#,
        right: r#"app.command(cmd("dice").arg(arg::int("sides")).run(|_: &Self, call: Call, _: i32| call.reply("d")));"#,
        says: &["这条命令还没有处理函数", "finish it with `.run(handler)`"],
    },
    Case {
        wrong: r#"#[derive(serde::Deserialize)] struct Prices { bread: i64 }
            let _ = app.config::<Prices>("prices.toml", "bread = 3")?;"#,
        right: r#"#[derive(serde::Deserialize)] struct Prices { bread: i64 }
            impl Config for Prices {}
            let _ = app.config::<Prices>("prices.toml", "bread = 3")?.bread;"#,
        says: &["`Prices` 还不能当配置用", "impl Config for Prices {}"],
    },
    // 类型不对。 / Wrong types.
    Case {
        wrong: r#"app.command(cmd("dice").arg(arg::int("sides")).run(|_: &Self, call: Call, sides: String| call.reply(sides)));"#,
        right: r#"app.command(cmd("dice").arg(arg::word("sides")).run(|_: &Self, call: Call, sides: String| call.reply(sides)));"#,
        says: &[
            "处理函数的参数和命令声明的不一致",
            "one parameter per .arg(..)",
        ],
    },
    Case {
        wrong: r#"app.on(|_: &Self, e: On<PlayerJoin>| e.player().name().len());"#,
        right: r#"app.on(|_: &Self, e: On<PlayerJoin>| { e.player().name().len(); });"#,
        says: &["处理函数不能返回 `usize`", "return nothing or `Result`"],
    },
    Case {
        wrong: r#"app.on(|_: &Self, _: On<String>| ());"#,
        right: r#"app.on(|_: &Self, _: On<PlayerQuit>| ());"#,
        says: &[
            "`app.on` 订阅不了 `std::string::String`",
            "an event name in the angle brackets",
        ],
    },
    Case {
        wrong: r#"let _ = button(Icon::new("lever"), |_: &Self, press: Press| press.slot);"#,
        right: r#"let _ = button(Icon::new("lever"), |_: &Self, press: Press| press.player.send("点了"));"#,
        says: &["按钮回调不能返回 `usize`"],
    },
    // 事件做不到的事。 / What an event cannot do.
    Case {
        wrong: r#"app.on(|_: &Self, e: On<PlayerJoin>| e.cancel());"#,
        right: r#"app.on(|_: &Self, e: On<PlayerChat>| e.cancel());"#,
        says: &[
            "是只读通知，不能取消",
            "listen to the event that comes before it",
        ],
    },
    Case {
        wrong: r#"app.watch(|_: &Self, e: Seen<PlayerChat>| e.cancel());"#,
        right: r#"app.watch(|_: &Self, e: Seen<PlayerChat>| { e.is_cancelled(); });"#,
        says: &["观察者只能看最终结果，改不了", "listen with `app.on(..)`"],
    },
    Case {
        wrong: r#"app.on(|_: &Self, e: On<EntityRide>| e.cancel());"#,
        right: r#"app.on_precise(|_: &Self, e: On<EntityRide>| e.cancel());"#,
        says: &["整个实体阶段改成单线程", "app.on_precise(..)"],
    },
    // 跨岛、跨时间用错对象。 / Objects used across islands or time.
    Case {
        wrong: r#"app.on(|_: &Self, e: On<PlayerDeath>| e.player().set_health(20.));"#,
        right: r#"app.on(|_: &Self, e: On<PlayerDeath>| -> Result {
            e.player().defer(|_: &Self, player| player.set_health(20.))?;
            Ok(())
        });"#,
        says: &[
            "只借到部分状态，够不着整座岛",
            "player.defer(|me: &Self, player| ..)",
        ],
    },
    Case {
        wrong: r#"app.command(cmd("feed").arg(arg::player("who")).run(|_: &Self, call: Call, who: PlayerId| -> Result {
            call.server().player(who).context("不在线")?.set_food(20, 5.)
        }));"#,
        right: r#"app.command(cmd("feed").arg(arg::player("who")).run(|_: &Self, call: Call, who: PlayerId| -> Result {
            call.server().with(who).run(|_: &Self, player: Player| player.set_food(20, 5.))?;
            Ok(())
        }));"#,
        says: &["够不着整座岛", "`Nowhere` 够不着背包"],
    },
    Case {
        wrong: r#"app.on(|_: &Self, e: On<PlayerJoin>| -> Result {
            let player = e.player();
            e.server().global().after(20).run(move |_: &Self, _: Server| player.send("欢迎"))?;
            Ok(())
        });"#,
        right: r#"app.on(|_: &Self, e: On<PlayerJoin>| -> Result {
            e.player().after(20, |_: &Self, player: Player| player.send("欢迎"))?;
            Ok(())
        });"#,
        says: &["OnlyInsideThisCallback", "cannot be s"],
    },
    Case {
        wrong: r#"app.command(cmd("wait").run(|_: &Self, player: Player| -> Result {
            player.flow(|_: Me<Self>, cx: Flow| async move {
                let player = cx.player()?;
                cx.sleep(20).await?;
                player.send("到点了")
            })?;
            Ok(())
        }));"#,
        right: r#"app.command(cmd("wait").run(|_: &Self, player: Player| -> Result {
            player.flow(|_: Me<Self>, cx: Flow| async move {
                cx.sleep(20).await?;
                cx.player()?.send("到点了")
            })?;
            Ok(())
        }));"#,
        says: &[
            "future cannot be sent between threads safely",
            "used across an await",
        ],
    },
    // 拿着存盘数据的一个版本去等，改数据的人就一直等它。
    // Holding a version of saved data while waiting would keep whoever changes it waiting.
    Case {
        wrong: r#"let list = app.saved::<Vec<i32>>("list")?;
        app.command(cmd("wait").run(move |_: &Self, player: Player| -> Result {
            let list = list.clone();
            player.flow(move |_: Me<Self>, cx: Flow| async move {
                let now = list.read();
                cx.sleep(20).await?;
                cx.player()?.send(now.len().to_string())
            })?;
            Ok(())
        }));"#,
        right: r#"let list = app.saved::<Vec<i32>>("list")?;
        app.command(cmd("wait").run(move |_: &Self, player: Player| -> Result {
            let list = list.clone();
            player.flow(move |_: Me<Self>, cx: Flow| async move {
                let now = list.read().len();
                cx.sleep(20).await?;
                cx.player()?.send(now.to_string())
            })?;
            Ok(())
        }));"#,
        says: &["future cannot be sent between threads safely", "Snapshot"],
    },
    Case {
        wrong: r#"app.command(cmd("all").run(|_: &Self, world: World, call: Call| call.reply(world.online()?.len().to_string())));"#,
        right: r#"app.command(cmd("all").whole_world().run(|_: &Self, world: World, call: Call| call.reply(world.online()?.len().to_string())));"#,
        says: &[
            "处理函数的参数和命令声明的不一致",
            "`.whole_world()` adds a `World`",
        ],
    },
    Case {
        wrong: r#"app.server().whole_world().every(20, |_: &Self, _: World| ())?;"#,
        right: r#"app.server().whole_world().run(|_: &Self, _: World| ())?;"#,
        says: &["只能跑一次，不能循环"],
    },
];

/// 宏指错插件、方法写了没登记，和上面不是一个样子。
/// The macro on something else and a method nobody registers do not fit the shape above.
#[test]
fn a_forgotten_registration_is_pointed_out() {
    let rustc = Rustc::find();
    let source = |rest: &str| format!("use bamboo_plugin::prelude::*;\nstruct Mine;\n{rest}");
    let plain = "impl Plugin for Mine { fn load(_: &mut App<Self>) -> Result<Self> { Ok(Self) } }";
    let (ok, output) = rustc.build(&source(&format!("{plain}\nplugin!(Mine);")));
    assert!(ok && output.is_empty(), "{output}");
    let (ok, output) = rustc.build(&source("plugin!(Mine);"));
    assert!(!ok && output.contains("`Mine` 不是插件"), "{output}");
    let handler = "impl Mine { fn joined(&self, _: On<PlayerJoin>) {} }";
    let (_, output) = rustc.build(&source(&format!("{plain}\n{handler}\nplugin!(Mine);")));
    assert!(output.contains("method `joined` is never used"), "{output}");
}

#[test]
fn mistakes_do_not_compile_and_the_error_says_why() {
    let rustc = Rustc::find();
    let source = |body: &str| {
        format!(
            "#![allow(dead_code)]\nuse bamboo_plugin::prelude::*;\nstruct Mine;\n\
             impl Plugin for Mine {{ fn load(app: &mut App<Self>) -> Result<Self> {{\n\
             {body}\nOk(Self) }} }}\nplugin!(Mine);"
        )
    };
    std::thread::scope(|scope| {
        for case in CASES {
            // 关掉 `config` 就没有这一样。 / Absent without `config`.
            if !cfg!(feature = "config") && case.wrong.contains("app.config") {
                continue;
            }
            let (rustc, source) = (&rustc, &source);
            scope.spawn(move || {
                let (ok, output) = rustc.build(&source(case.right));
                assert!(ok, "{}\n{output}", case.right);
                let (ok, output) = rustc.build(&source(case.wrong));
                assert!(!ok, "compiled: {}", case.wrong);
                for part in case.says {
                    assert!(
                        output.contains(part),
                        "missing {part:?} for {}\n{output}",
                        case.wrong
                    );
                }
            });
        }
    });
}

struct Rustc {
    kit: PathBuf,
    serde: PathBuf,
    deps: BTreeSet<PathBuf>,
}
impl Rustc {
    /// 让 cargo 说出这次用的库文件；测试前刚编过，不会再编一遍。
    /// Asks cargo which library files belong to this build; they were just built.
    fn find() -> Self {
        let mut cargo = Command::new(env!("CARGO"));
        cargo
            .args([
                "test",
                "-p",
                "bamboo-plugin",
                "--test",
                "misuse",
                "--no-run",
            ])
            .args(["--offline", "--message-format=json"])
            .current_dir(env!("CARGO_MANIFEST_DIR"));
        if !cfg!(feature = "config") {
            cargo.arg("--no-default-features");
        }
        if !cfg!(debug_assertions) {
            cargo.arg("--release");
        }
        let output = cargo.stderr(Stdio::inherit()).output().unwrap();
        assert!(output.status.success());
        let lines: Vec<serde_json::Value> = output
            .stdout
            .split(|byte| *byte == b'\n')
            .filter_map(|line| serde_json::from_slice(line).ok())
            .collect();
        let library = |name: &str| {
            let files = lines
                .iter()
                .filter(|line| line["target"]["name"] == name)
                .filter_map(|line| line["filenames"].as_array())
                .flatten();
            let mut found = files.filter_map(|file| file.as_str().filter(|f| f.ends_with(".rlib")));
            PathBuf::from(found.next_back().unwrap_or_else(|| panic!("no {name}")))
        };
        // 有的 cargo 把依赖都放进 `deps/`，有的给每个包一个目录。
        // Some versions of cargo keep every dependency in `deps/`, others give each its own directory.
        let files = lines.iter().filter_map(|line| line["filenames"].as_array());
        let files = files.flatten().filter_map(|file| file.as_str());
        let mut deps: BTreeSet<_> = files
            .filter_map(|file| Some(Path::new(file).parent()?.to_owned()))
            .collect();
        let kit = library("bamboo_plugin");
        deps.insert(kit.parent().unwrap().join("deps"));
        Self {
            serde: library("serde"),
            kit,
            deps,
        }
    }
    /// 只检查，产出的写进标准输出丢掉。 / Checks only; what it emits goes to stdout and is dropped.
    fn build(&self, source: &str) -> (bool, String) {
        let lib = |name: &str, path: &Path| format!("{name}={}", path.display());
        let mut child = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
            .args(["--edition=2024", "--crate-type=lib", "--crate-name=mine"])
            .args(["--emit=metadata=-", "--color=never", "-"])
            .args(
                self.deps
                    .iter()
                    .map(|dir| format!("-Ldependency={}", dir.display())),
            )
            .args(["--extern", &lib("bamboo_plugin", &self.kit)])
            .args(["--extern", &lib("serde", &self.serde)])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(source.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&output.stderr).into_owned();
        (output.status.success(), text)
    }
}
