//! 每个服务器自己的欢迎语、新人说明和服规，都是纯文本。
//! Each server's own greeting, first-visit guidance and rules, all plain text.
use bamboo_plugin::prelude::*;
use serde::Deserialize;

const SHOWN: PersistentKey<i8> = PersistentKey::new("first_join");

/// 0.1 的配置没有分页，最多 32 行一起显示。
/// 0.1 configurations had no pages and showed up to 32 lines together.
fn legacy_page_size() -> usize {
    32
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    welcome: Vec<String>,
    #[serde(default)]
    first_join: Vec<String>,
    #[serde(default = "legacy_page_size")]
    rules_per_page: usize,
    rules: Vec<String>,
}
impl Settings {
    fn pages(&self) -> usize {
        self.rules.len().div_ceil(self.rules_per_page)
    }
}
impl Config for Settings {
    fn check(&self) -> Result<(), Problem> {
        for (key, lines, least, most) in [
            ("welcome", &self.welcome, 0, 8),
            ("first_join", &self.first_join, 0, 8),
            ("rules", &self.rules, 1, 32),
        ] {
            let count = (least..=most).contains(&lines.len());
            Problem::unless(count, key, format!("要 {least}–{most} 行"))?;
            for (i, line) in lines.iter().enumerate() {
                let ok =
                    !line.trim().is_empty() && line.len() <= 512 && !line.contains(['\n', '\r']);
                Problem::unless(ok, format!("{key}[{i}]"), "要 1–512 字节，不能空着")?;
            }
        }
        let size = (1..=32).contains(&self.rules_per_page);
        Problem::unless(size, "rules_per_page", "要在 1–32 之间")
    }
}

struct Welcome {
    settings: Live<Settings>,
}
impl Welcome {
    fn send(&self, to: Call, lines: &[String]) -> Result {
        let name = to.name();
        lines
            .iter()
            .try_for_each(|line| to.reply(line.replace("{player}", &name)))
    }
    fn greet(&self, player: Player) -> Result {
        self.send(player.into(), &self.settings.welcome)?;
        if self.settings.first_join.is_empty() {
            return Ok(());
        }
        // 只有确认没有标记才写，读不懂的旧数据原样留着。
        // Only a confirmed missing marker is written; data we cannot read stays as it is.
        match player.read(&SHOWN) {
            Ok(Some(1)) => Ok(()),
            Ok(None) => {
                self.send(player.into(), &self.settings.first_join)?;
                let saved = player.write(&SHOWN, &1);
                saved.context("新人说明标记未能保存，下次进服可能重复发送")
            }
            other => Err(Error::new(format!(
                "新人说明标记读不懂，保留原数据并跳过：{other:?}"
            ))),
        }
    }
    fn welcome(&self, call: Call) -> Result {
        match self.settings.welcome.as_slice() {
            [] => self.rules(call, 1),
            lines => self.send(call, lines),
        }
    }
    fn first(&self, call: Call) -> Result {
        match self.settings.first_join.as_slice() {
            [] => call.reply("本服未设置新人说明。输入 /rules 查看服规。"),
            lines => self.send(call, lines),
        }
    }
    /// `page` 已经由命令参数的范围查过。 / `page` was already checked by the argument's range.
    fn rules(&self, call: Call, page: i32) -> Result {
        let (pages, at) = (self.settings.pages(), page as usize);
        let mut all = self.settings.rules.chunks(self.settings.rules_per_page);
        self.send(call, all.nth(at - 1).unwrap_or_default())?;
        match at {
            _ if pages == 1 => Ok(()),
            _ if at == pages => call.reply(format!("服规第 {at}/{pages} 页")),
            _ => call.reply(format!("服规第 {at}/{pages} 页 · 下一页 /rules {}", at + 1)),
        }
    }
}

impl Plugin for Welcome {
    fn load(app: &mut App<Self>) -> Result<Self> {
        let settings: Live<Settings> =
            app.config("config.toml", include_str!("../default.toml"))?;
        let pages = settings.pages() as i32;
        app.on(|me: &Self, e: On<PlayerJoin>| me.greet(e.player()));
        app.command(
            cmd("welcome")
                .about("再看一遍欢迎语")
                .run(Self::welcome)
                .sub(cmd("first").about("新人说明").run(Self::first)),
        );
        app.command(
            cmd("rules")
                .about("查看服规")
                .arg(arg::int("page").range(1..=pages).or(1))
                .run(Self::rules),
        );
        Ok(Self { settings })
    }
    fn enable(&self, server: Server) -> Result {
        server.info("欢迎语和 /rules 已就绪");
        Ok(())
    }
}

plugin!(Welcome, static_when = test);

#[cfg(test)]
mod tests {
    use super::*;
    use bamboo_plugin_test::{Mode, Output, World};
    use std::fs;

    /// 同一个入口同一时间只能属于一个世界。 / One entry belongs to one world at a time.
    static ONE_WORLD: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn messages(world: &mut World, player: bamboo_plugin_test::Player) -> Vec<String> {
        world
            .take_output(player)
            .iter()
            .filter_map(|message| match message {
                Output::SystemMessage {
                    text,
                    overlay: false,
                } => text
                    .literal()
                    .filter(|line| !line.is_empty())
                    .map(str::to_owned),
                _ => None,
            })
            .collect()
    }

    fn start(dir: &std::path::Path, mode: Mode) -> World {
        let mut builder = World::builder().mode(mode);
        unsafe { builder.register("bamboo_welcome", dir, bamboo_plugin_v1) };
        builder.build().unwrap()
    }

    #[test]
    fn create_once_and_never_replace_a_bad_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let default = include_str!("../default.toml");
        assert!(Live::<Settings>::open(path.clone(), default).is_ok());
        assert_eq!(fs::read_to_string(&path).unwrap(), default);
        for (invalid, line, why) in [
            ("welcome = []\nrules = []", "2", "要 1–32 行"),
            ("welcome = [1]", "1", "expected a string"),
            ("welcome = ['']\nrules=['a']", "1", "welcome[0]"),
            (
                "welcome = []\nrules=['a']\nfirst_join = [\n'好',\n'  ']",
                "5",
                "first_join[1]",
            ),
            (
                "welcome = []\nrules=['a']\nrules_per_page = 0",
                "3",
                "要在 1–32 之间",
            ),
            (
                "welcome = []\nrules=['a']\nrules_per_page = 33",
                "3",
                "要在 1–32 之间",
            ),
        ] {
            fs::write(&path, invalid).unwrap();
            let error = Live::<Settings>::open(path.clone(), default)
                .err()
                .unwrap()
                .to_string();
            assert!(
                error.starts_with(&format!("config.toml:{line}")) && error.contains(why),
                "{error}"
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
        }
    }

    #[test]
    fn greetings_and_commands_only_reach_the_intended_player() {
        let _guard = ONE_WORLD.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("config.toml"),
            "welcome = ['你好，{player}！']\nrules = ['第一条', '第二条']",
        )
        .unwrap();
        let mut world = start(dir.path(), Mode::Lockstep);
        let one = world.join("Ari").unwrap();
        let two = world.join("Sam").unwrap();
        assert_eq!(messages(&mut world, one), ["你好，Ari！"]);
        assert_eq!(messages(&mut world, two), ["你好，Sam！"]);
        assert!(world.command(one, "/rules"));
        assert!(world.command(two, "/bamboo_welcome:welcome"));
        world.tick(2);
        assert_eq!(messages(&mut world, one), ["第一条", "第二条"]);
        assert_eq!(messages(&mut world, two), ["你好，Sam！"]);
        drop(world);

        fs::write(
            dir.path().join("config.toml"),
            "welcome = []\nrules = ['全服规则']",
        )
        .unwrap();
        let mut world = start(dir.path(), Mode::Lockstep);
        let alice = world.join("Alice").unwrap();
        assert!(messages(&mut world, alice).is_empty());
        assert!(world.command(alice, "/welcome"));
        world.tick(2);
        assert_eq!(messages(&mut world, alice), ["全服规则"]);
        assert!(world.command(alice, "/welcome first"));
        world.tick(2);
        assert_eq!(
            messages(&mut world, alice),
            ["本服未设置新人说明。输入 /rules 查看服规。"]
        );
    }

    #[test]
    fn rules_are_paged_and_shown_to_whoever_asked() {
        let _guard = ONE_WORLD.lock().unwrap_or_else(|e| e.into_inner());
        for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join("config.toml"),
                "welcome = ['Hi {player}']\nfirst_join = ['Guide for {player}']\nrules = ['A', 'B', 'C {player}']\nrules_per_page = 2").unwrap();
            let mut world = start(dir.path(), mode);
            let new = world.join("New").unwrap();
            assert_eq!(messages(&mut world, new), ["Hi New", "Guide for New"]);
            let other = world.join("Bob").unwrap();
            assert_eq!(messages(&mut world, other), ["Hi Bob", "Guide for Bob"]);
            for (input, expected) in [
                ("/welcome", vec!["Hi New"]),
                ("/bamboo_welcome:welcome first", vec!["Guide for New"]),
                ("/rules", vec!["A", "B", "服规第 1/2 页 · 下一页 /rules 2"]),
                ("/rules 2", vec!["C New", "服规第 2/2 页"]),
                // 写错的由命令系统标红，插件不出声。 / The command system marks mistakes itself.
                ("/rules 0", vec![]),
                ("/rules -1", vec![]),
                ("/rules 3", vec![]),
                ("/rules 2 1", vec![]),
                ("/rules 999999999999999999999999", vec![]),
            ] {
                assert!(world.command(new, input));
                world.tick(20);
                assert_eq!(messages(&mut world, new), expected, "{input}");
                assert!(messages(&mut world, other).is_empty());
            }
        }
    }

    mod onboarding {
        use super::*;

        // 只在测试里用的外壳：进服前先写好旧标记，进服后核对它还在，也能再迎接一次在线的人。
        // A test-only wrapper that writes old markers before the greeting, checks them afterwards
        // and can greet a connected player again.
        struct Fixture(Welcome);
        const TEXT: PersistentKey<String> = PersistentKey::new("first_join");

        impl Fixture {
            fn joined(&self, e: On<PlayerJoin>) -> Result {
                let player = e.player();
                match player.name().as_str() {
                    "Known" => player.write(&SHOWN, &1)?,
                    "Unknown" => player.write(&SHOWN, &7)?,
                    "Broken" => player.write(&TEXT, &"preserve".to_owned())?,
                    _ => {}
                }
                let greeted = self.0.greet(player);
                let kept = match player.name().as_str() {
                    "Unknown" => greeted.is_err() && player.read(&SHOWN)? == Some(7),
                    "Broken" => {
                        greeted.is_err() && player.read(&TEXT)?.as_deref() == Some("preserve")
                    }
                    _ => greeted.is_ok() && player.read(&SHOWN)? == Some(1),
                };
                match kept {
                    true => player.send("verified marker"),
                    false => Ok(()),
                }
            }
        }
        impl Plugin for Fixture {
            fn load(app: &mut App<Self>) -> Result<Self> {
                app.on(Self::joined);
                app.command(cmd("again").run(|me: &Self, player: Player| me.0.greet(player)));
                let settings = app.config("config.toml", "")?;
                Ok(Self(Welcome { settings }))
            }
        }
        plugin!(Fixture, static_when = test);

        #[test]
        fn remembers_each_player_and_preserves_bad_markers() {
            for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
                let dir = tempfile::tempdir().unwrap();
                fs::write(
                    dir.path().join("config.toml"),
                    "welcome = ['Hi {player}']\nfirst_join = ['Guide for {player}']\nrules = ['A']",
                )
                .unwrap();
                let mut builder = World::builder().mode(mode);
                unsafe { builder.register("bamboo_welcome", dir.path(), bamboo_plugin_v1) };
                let mut world = builder.build().unwrap();
                let new = world.join("New").unwrap();
                assert_eq!(
                    messages(&mut world, new),
                    ["Hi New", "Guide for New", "verified marker"]
                );
                for name in ["Known", "Broken", "Unknown"] {
                    let p = world.join(name).unwrap();
                    assert_eq!(
                        messages(&mut world, p),
                        [format!("Hi {name}"), "verified marker".to_owned()]
                    );
                }
                assert!(messages(&mut world, new).is_empty());
                assert!(world.command(new, "/again"));
                world.tick(3);
                assert_eq!(messages(&mut world, new), ["Hi New"]);
                // 测试服给下一个连接新的身份，同名也一样。
                // The harness gives the next connection a new identity even under the same name.
                assert!(world.leave(new));
                world.tick(2);
                let namesake = world.join("New").unwrap();
                assert_eq!(
                    messages(&mut world, namesake),
                    ["Hi New", "Guide for New", "verified marker"]
                );
            }
        }
    }
}
