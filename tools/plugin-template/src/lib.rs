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
    use bamboo_plugin_test::{EventOutcome, Output, World};

    #[test]
    fn hides_quiet_chat_and_greets_on_command() {
        let manifest: toml::Table = toml::from_str(include_str!("../plugin.toml")).unwrap();
        assert_eq!(
            manifest["abi"].as_integer(),
            Some(i64::from(abi::ABI_MAJOR))
        );
        let id = manifest["id"].as_str().unwrap();
        let mut builder = World::builder();
        unsafe { builder.register(id, env!("CARGO_MANIFEST_DIR"), bamboo_plugin_v1) };
        let mut world = builder.build().unwrap();
        let player = world.join("Author").unwrap();

        assert!(world.chat(player, "quiet"));
        assert!(world.command(player, &format!("/{id}:hello Bamboo")));
        world.tick(1);

        assert_eq!(
            world.take_events(),
            [EventOutcome {
                kind: abi::PLAYER_CHAT,
                cancelled: true
            }]
        );
        let output = world.take_output(player);
        let messages: Vec<_> = output
            .iter()
            .filter_map(|message| match message {
                Output::SystemMessage {
                    text,
                    overlay: false,
                } => text.literal(),
                _ => None,
            })
            .collect();
        assert_eq!(messages, ["Quiet message hidden.", "Hello, Bamboo!"]);
        assert!(
            output.iter().any(
                |message| matches!(message, Output::Title(text) if text.literal() == Some("Hello, Bamboo!"))
            )
        );
        assert!(output.iter().any(
            |message| matches!(message, Output::Subtitle(text) if text.literal() == Some("Welcome"))
        ));
    }
}
