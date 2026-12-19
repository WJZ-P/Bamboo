//! Per-server, plain-text messages. Read configuration once, not on every join.
use bamboo_plugin::{Api, Event, EventData, Logger, Plugin, Registrar, Status, abi, export_plugin};
use serde::Deserialize;
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

const WELCOME: u64 = 0;
const RULES: u64 = 1;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Messages {
    welcome: Vec<String>,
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
            || messages.welcome.iter().chain(&messages.rules).any(|line| {
                line.trim().is_empty() || line.len() > 512 || line.contains(['\n', '\r'])
            })
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected 0–8 welcome lines and 1–32 rules; each line must be 1–512 bytes",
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
            if player == 0 {
                self.log.log(abi::LOG_INFO, &message);
            } else {
                self.api.message(player, &message)?;
            }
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
        if matches!(event.data, EventData::Join) {
            self.send(event.player, &self.messages.welcome)?;
        }
        Ok(())
    }

    fn on_command(&self, player: abi::Handle, _: &str, command: u64) -> Result<(), Status> {
        match command {
            WELCOME if self.messages.welcome.is_empty() => self.send(player, &self.messages.rules),
            WELCOME => self.send(player, &self.messages.welcome),
            RULES => self.send(player, &self.messages.rules),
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
    }
}
