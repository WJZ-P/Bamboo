//! Per-server, plain-text messages. Read configuration once, not on every join.
use bamboo_plugin::{
    Api, DataTarget, Event, EventData, Logger, PersistentKey, Plugin, Registrar, Status, abi,
    export_plugin,
};
use serde::Deserialize;
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

const WELCOME: u64 = 0;
const RULES: u64 = 1;
const SHOWN: PersistentKey<i8> = PersistentKey::new("first_join");

// 0.1 configurations had up to 32 lines and always displayed them together.
fn legacy_page_size() -> usize {
    32
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Messages {
    welcome: Vec<String>,
    #[serde(default)]
    first_join: Vec<String>,
    #[serde(default = "legacy_page_size")]
    rules_per_page: usize,
    rules: Vec<String>,
}

impl Messages {
    fn load(directory: &Path) -> io::Result<Self> {
        let path = directory.join("config.toml");
        if !path.try_exists()? {
            let mut file = tempfile::NamedTempFile::new_in(directory)?;
            file.write_all(include_bytes!("../default.toml"))?;
            file.as_file().sync_all()?;
            if let Err(e) = file.persist_noclobber(&path)
                && e.error.kind() != io::ErrorKind::AlreadyExists
            {
                return Err(e.error);
            }
        }
        let contents = fs::read_to_string(path)?;
        let messages: Self = toml::from_str(&contents)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        if messages.rules.is_empty()
            || messages.rules.len() > 32
            || messages.welcome.len() > 8
            || messages.first_join.len() > 8
            || !(1..=32).contains(&messages.rules_per_page)
            || messages
                .welcome
                .iter()
                .chain(&messages.first_join)
                .chain(&messages.rules)
                .any(|line| {
                    line.trim().is_empty() || line.len() > 512 || line.contains(['\n', '\r'])
                })
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected 0–8 lines each for welcome and first_join, 1–32 rules and rules_per_page = 1–32; each line must be 1–512 bytes",
            ));
        }
        Ok(messages)
    }
}

struct Welcome {
    messages: Messages,
    api: Api,
    log: Logger,
}

impl Welcome {
    fn reply(&self, player: abi::Handle, text: &str) -> Result<(), Status> {
        // The host treats message(0, ...) as a server-wide broadcast.
        if player == 0 {
            self.log.log(abi::LOG_INFO, text);
            Ok(())
        } else {
            self.api.message(player, text)
        }
    }

    fn send(&self, player: abi::Handle, lines: &[String]) -> Result<(), Status> {
        if lines.is_empty() {
            return Ok(());
        }
        let name = if player == 0 {
            "Console".to_owned()
        } else {
            self.api.player_name(player)?
        };
        for line in lines {
            let message = line.replace("{player}", &name);
            self.reply(player, &message)?;
        }
        Ok(())
    }

    fn greet(&self, player: abi::Handle) -> Result<(), Status> {
        self.send(player, &self.messages.welcome)?;
        if self.messages.first_join.is_empty() {
            return Ok(());
        }
        // The host keeps this private key in the player's UUID-scoped save.
        // Only a confirmed missing key is writable: keep bad or newer data.
        let target = DataTarget::player(player);
        match SHOWN.get(self.api, target) {
            Ok(Some(1)) => {}
            Ok(None) => {
                self.send(player, &self.messages.first_join)?;
                if let Err(e) = SHOWN.set(self.api, target, &1) {
                    self.log.log(
                        abi::LOG_ERROR,
                        &format!("新人说明标记未能保存，下次进服可能重复发送：{e:?}"),
                    );
                }
            }
            other => {
                self.log.log(
                    abi::LOG_ERROR,
                    &format!("无法识别或读取新人说明标记，保留原数据并跳过自动发送：{other:?}"),
                );
            }
        }
        Ok(())
    }

    fn rules(&self, player: abi::Handle, args: &str) -> Result<(), Status> {
        let size = self.messages.rules_per_page;
        let pages = self.messages.rules.len().div_ceil(size);
        let page = if args.is_empty() {
            1
        } else if let Ok(page) = args.parse::<usize>()
            && (1..=pages).contains(&page)
        {
            page
        } else {
            return self.reply(
                player,
                &format!("用法：/rules [页码]，页码范围 1–{pages}。"),
            );
        };
        let start = (page - 1) * size;
        let end = (start + size).min(self.messages.rules.len());
        self.send(player, &self.messages.rules[start..end])?;
        if pages > 1 {
            let mut footer = format!("服规第 {page}/{pages} 页");
            if page < pages {
                footer.push_str(&format!(" · 下一页 /rules {}", page + 1));
            }
            self.reply(player, &footer)?;
        }
        Ok(())
    }
}

impl Plugin for Welcome {
    fn on_load(registrar: &Registrar) -> Result<Self, Status> {
        let log = registrar.logger();
        let messages = Messages::load(registrar.plugin_dir()).map_err(|error| {
            log.log(abi::LOG_ERROR, &format!("config.toml: {error}"));
            Status::INVALID
        })?;
        registrar.event(abi::PLAYER_JOIN, abi::NORMAL, false, 0)?;
        registrar.command("welcome", 0, WELCOME)?;
        registrar.command("rules", 0, RULES)?;
        Ok(Self {
            messages,
            api: registrar.api(),
            log,
        })
    }

    fn on_enable(&self) -> Status {
        self.log
            .log(abi::LOG_INFO, "Welcome messages and /rules ready");
        Status::OK
    }

    fn on_disable(&self) -> Status {
        Status::OK
    }

    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        if matches!(event.data, EventData::Join) && event.player != 0 {
            self.greet(event.player)?;
        }
        Ok(())
    }

    fn on_command(&self, player: abi::Handle, args: &str, command: u64) -> Result<(), Status> {
        match (command, args.trim()) {
            (WELCOME, "") if self.messages.welcome.is_empty() => self.rules(player, ""),
            (WELCOME, "") => self.send(player, &self.messages.welcome),
            (WELCOME, "first") if self.messages.first_join.is_empty() => {
                self.reply(player, "本服未设置新人说明。输入 /rules 查看服规。")
            }
            (WELCOME, "first") => self.send(player, &self.messages.first_join),
            (WELCOME, _) => self.reply(player, "用法：/welcome 或 /welcome first。"),
            (RULES, args) => self.rules(player, args),
            _ => Err(Status::INVALID),
        }
    }
}

export_plugin!(Welcome, static_when = test);

#[cfg(test)]
mod tests {
    use super::*;
    use bamboo_plugin_test::{Output, Player, World};

    fn messages(world: &mut World, player: Player) -> Vec<String> {
        world
            .take_output(player)
            .iter()
            .filter_map(|message| match message {
                Output::SystemMessage {
                    text,
                    overlay: false,
                } => text.literal().map(str::to_owned),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn create_once_and_never_replace_a_bad_config() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!Messages::load(dir.path()).unwrap().welcome.is_empty());
        let path = dir.path().join("config.toml");
        for invalid in [
            "welcome = []\nrules = []",
            "welcome = [1]",
            "welcome = ['']\nrules=['a']",
            "welcome = []\nrules=['a']\nfirst_join = ['  ']",
            "welcome = []\nrules=['a']\nrules_per_page = 0",
            "welcome = []\nrules=['a']\nrules_per_page = 33",
        ] {
            fs::write(&path, invalid).unwrap();
            assert!(Messages::load(dir.path()).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
        }
    }

    #[test]
    fn greetings_and_commands_only_reach_the_intended_player() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("config.toml"),
            "welcome = ['你好，{player}！']\nrules = ['第一条', '第二条']",
        )
        .unwrap();
        let mut builder = World::builder();
        unsafe { builder.register("bamboo_welcome", dir.path(), bamboo_plugin_v1) };
        let mut world = builder.build().unwrap();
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
        let mut builder = World::builder();
        unsafe { builder.register("bamboo_welcome", dir.path(), bamboo_plugin_v1) };
        let mut world = builder.build().unwrap();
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

    mod onboarding {
        use super::*;
        use bamboo_plugin_test::Mode;

        // A test-only wrapper can preload saved keys in the same namespace.
        // It also replays the greeting for a connected player without giving
        // the production plugin any test commands or extra permissions.
        struct Fixture(Welcome);
        const AGAIN: u64 = 42;
        const TEXT: PersistentKey<String> = PersistentKey::new("first_join");

        impl Plugin for Fixture {
            fn on_load(reg: &Registrar) -> Result<Self, Status> {
                reg.command("again", 0, AGAIN)?;
                Ok(Self(Welcome::on_load(reg)?))
            }
            fn on_enable(&self) -> Status {
                self.0.on_enable()
            }
            fn on_disable(&self) -> Status {
                self.0.on_disable()
            }
            fn on_event(&self, event: &mut Event<'_>, user: u64) -> Result<(), Status> {
                let api = self.0.api;
                let player = event.player;
                let owner = DataTarget::player(player);
                let name = api.player_name(player)?;
                match name.as_str() {
                    "Known" => SHOWN.set(api, owner, &1)?,
                    "Unknown" => SHOWN.set(api, owner, &7)?,
                    "Broken" => TEXT.set(api, owner, &"preserve".to_owned())?,
                    _ => {}
                }
                self.0.on_event(event, user)?;
                let preserved = match name.as_str() {
                    "Unknown" => SHOWN.get(api, owner)? == Some(7),
                    "Broken" => TEXT.get(api, owner)?.as_deref() == Some("preserve"),
                    _ => SHOWN.get(api, owner)? == Some(1),
                };
                if preserved {
                    api.message(player, "verified marker")?;
                }
                Ok(())
            }
            fn on_command(&self, player: abi::Handle, args: &str, user: u64) -> Result<(), Status> {
                if user == AGAIN {
                    self.0.greet(player)
                } else {
                    self.0.on_command(player, args, user)
                }
            }
        }
        export_plugin!(Fixture, static_when = test);

        #[test]
        fn remembers_each_player_preserves_bad_markers_and_pages_privately() {
            for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
                let dir = tempfile::tempdir().unwrap();
                fs::write(dir.path().join("config.toml"),
                    "welcome = ['Hi {player}']\nfirst_join = ['Guide for {player}']\nrules = ['A', 'B', 'C {player}']\nrules_per_page = 2").unwrap();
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
                    assert!(world.command(p, "/welcome first"));
                    world.tick(3);
                    assert_eq!(messages(&mut world, p), [format!("Guide for {name}")]);
                }
                let other = world.join("Bob").unwrap();
                assert_eq!(
                    messages(&mut world, other),
                    ["Hi Bob", "Guide for Bob", "verified marker"]
                );
                assert!(messages(&mut world, new).is_empty());
                for (input, expected) in [
                    ("/again", vec!["Hi New"]),
                    ("/welcome", vec!["Hi New"]),
                    ("/bamboo_welcome:welcome first", vec!["Guide for New"]),
                    ("/rules", vec!["A", "B", "服规第 1/2 页 · 下一页 /rules 2"]),
                    ("/rules 2", vec!["C New", "服规第 2/2 页"]),
                ] {
                    assert!(world.command(new, input));
                    world.tick(20);
                    assert_eq!(messages(&mut world, new), expected);
                    assert!(messages(&mut world, other).is_empty());
                }
                for invalid in ["0", "-1", "3", "2 1", "999999999999999999999999"] {
                    assert!(world.command(new, &format!("/rules {invalid}")));
                    world.tick(20);
                    assert_eq!(
                        messages(&mut world, new),
                        ["用法：/rules [页码]，页码范围 1–2。"]
                    );
                    assert!(messages(&mut world, other).is_empty());
                }
                // The harness assigns a new UUID to the next connection even if its name matches.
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
