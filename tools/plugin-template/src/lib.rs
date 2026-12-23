use bamboo_plugin::{Api, Event, EventData, Logger, Plugin, Registrar, Status, abi, export_plugin};

struct Greeter {
    api: Api,
    log: Logger,
}

impl Plugin for Greeter {
    fn on_load(registrar: &Registrar) -> Result<Self, Status> {
        registrar.event(abi::PLAYER_CHAT, abi::NORMAL, false, 0)?;
        registrar.command("hello", 0, 0)?;
        Ok(Self {
            api: registrar.api(),
            log: registrar.logger(),
        })
    }

    fn on_enable(&self) -> Status {
        self.log.log(abi::LOG_INFO, "greeter enabled")
    }

    fn on_disable(&self) -> Status {
        self.log.log(abi::LOG_INFO, "greeter disabled")
    }

    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        if matches!(event.data, EventData::Chat("quiet")) {
            event.set_cancelled(true);
            self.api.message(event.player, "Quiet message hidden.")?;
        }
        Ok(())
    }

    fn on_command(&self, player: abi::Handle, args: &str, _: u64) -> Result<(), Status> {
        let name = if args.is_empty() { "player" } else { args };
        let greeting = format!("Hello, {name}!");
        self.api.message(player, &greeting)?;
        // 控制台执行时句柄是 0，没有屏幕可显示标题。
        // The console runs commands with handle 0 and has no screen for a title.
        if player != 0 {
            self.api.title(player, &greeting, "Welcome")?;
        }
        Ok(())
    }
}

export_plugin!(Greeter, static_when = test);

#[cfg(test)]
mod tests {
    use super::*;
    use bamboo_plugin_test::{EventOutcome, Received, World};

    /// 库名就是插件 id。 / The library is named after the plugin id.
    const ID: &str = env!("CARGO_CRATE_NAME");

    #[test]
    fn manifest_matches_the_library_and_the_sdk() {
        let manifest: toml::Table = toml::from_str(include_str!("../plugin.toml")).unwrap();
        assert_eq!(
            manifest["abi"].as_integer(),
            Some(i64::from(abi::ABI_MAJOR))
        );
        assert_eq!(manifest["id"].as_str(), Some(ID));
    }

    #[test]
    fn hides_quiet_chat_and_greets_on_command() {
        World::both_modes(ID, bamboo_plugin_v1, |world| {
            let author = world.join("Author").unwrap();
            world.tick(1);
            world.take_events();
            world.received(author);
            world.lines(author);

            world.chat(author, "quiet");
            world.tick(1);
            let hidden = EventOutcome {
                kind: abi::PLAYER_CHAT,
                cancelled: true,
            };
            assert_eq!(world.take_events(), [hidden]);
            assert_eq!(world.lines(author), ["Quiet message hidden."]);

            assert_eq!(world.run(author, "/hello Bamboo"), ["Hello, Bamboo!"]);
            let titles: Vec<_> = world
                .received(author)
                .into_iter()
                .filter_map(|packet| match packet {
                    Received::Title(text) | Received::Subtitle(text) => Some(text.plain()),
                    _ => None,
                })
                .collect();
            assert!(titles.iter().any(|text| text == "Hello, Bamboo!"));
            assert!(titles.iter().any(|text| text == "Welcome"));
        });
    }
}
