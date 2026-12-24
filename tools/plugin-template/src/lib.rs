use bamboo_plugin::prelude::*;

struct Greeter;

impl Greeter {
    fn hide_quiet(&self, e: On<PlayerChat>) -> Result {
        if e.text() == "quiet" {
            e.cancel();
            e.player().send("Quiet message hidden.")?;
        }
        Ok(())
    }

    fn hello(&self, call: Call, name: Option<String>) -> Result {
        let greeting = format!("Hello, {}!", name.as_deref().unwrap_or("player"));
        call.reply(greeting.clone())?;
        // 控制台没有屏幕可显示标题。 / The console has no screen for a title.
        match call.try_player() {
            Some(player) => player.title(greeting, "Welcome"),
            None => Ok(()),
        }
    }
}

impl Plugin for Greeter {
    fn load(app: &mut App<Self>) -> Result<Self> {
        app.on(Self::hide_quiet);
        app.command(
            cmd("hello")
                .about("Say hello")
                .arg(arg::rest("name").optional())
                .run(Self::hello),
        );
        Ok(Self)
    }

    fn enable(&self, server: Server) -> Result {
        server.info("greeter enabled");
        Ok(())
    }
}

plugin!(Greeter, static_when = test);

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
