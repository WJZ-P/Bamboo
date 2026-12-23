//! 高层写法和别的东西打交道：旧写法的插件、服主改过的文字、权限插件、开发重启、坏掉的数据。
//!
//! The high-level style next to everything else: a plugin of the older style, phrases edited by
//! the owner, permission providers, dev restarts and damaged data.
#![cfg(feature = "config")]
use bamboo_plugin_test::{Mode, Output, Player as Fake, World as Test};
use std::{
    path::Path,
    sync::{Mutex, MutexGuard},
};

/// 旧写法，一个字都没改。 / The older style, not a word changed.
mod older {
    use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi, export_plugin};
    struct Older(Api);
    impl Plugin for Older {
        fn on_load(reg: &Registrar) -> Result<Self, Status> {
            reg.event(abi::PLAYER_CHAT, abi::NORMAL, false, 7)?;
            reg.command("older", 0, 3)?;
            Ok(Self(reg.api()))
        }
        fn on_event(&self, event: &mut Event<'_>, user: u64) -> Result<(), Status> {
            assert_eq!(user, 7);
            if let EventData::Chat(message) = event.data
                && message == "both"
            {
                self.0.message(event.player, "older heard it")?;
            }
            Ok(())
        }
        fn on_command(&self, player: abi::Handle, _: &str, user: u64) -> Result<(), Status> {
            assert_eq!(user, 3);
            self.0.message(player, "older")
        }
    }
    export_plugin!(Older, static_when = test);
}

mod newer {
    use bamboo_plugin::prelude::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    pub struct Newer {
        said: AtomicU32,
        messages: Messages,
        scores: Saved<Vec<u32>>,
    }
    impl Plugin for Newer {
        fn load(app: &mut App<Self>) -> Result<Self> {
            let messages = app.messages(&[
                ("zh_cn", "hi = \"你好 {name}\"\nonly = \"只有中文\""),
                (
                    "en_us",
                    "hi = \"Hello <gold>{name}</gold>\"\n\"bamboo.player_only\" = \"Ask a player.\"",
                ),
            ])?;
            app.on(|me: &Self, e: On<PlayerChat>| {
                me.said.fetch_add(1, Ordering::Relaxed);
                match e.text() {
                    "both" => e.player().send("newer heard it"),
                    _ => Ok(()),
                }
            });
            app.permission("newer.vip", 2);
            app.permission_provider(|_, player, node| {
                (node == "newer.vip").then(|| player.name == "Ari")
            });
            app.command(
                cmd("newer")
                    .sub(cmd("hi").run(|_: &Self, player: Player| {
                        player.tell("hi", &[("name", player.name().into())])
                    }))
                    .sub(cmd("only").run(|_: &Self, player: Player| player.tell("only", &[])))
                    .sub(cmd("reload").run(|me: &Self, call: Call| {
                        me.messages.reload()?;
                        call.reply("reloaded")
                    }))
                    .sub(cmd("vip").run(|_: &Self, player: Player| {
                        player.send(player.has("newer.vip").to_string())
                    }))
                    .sub(cmd("said").run(|me: &Self, player: Player| {
                        player.send(me.said.load(Ordering::Relaxed).to_string())
                    }))
                    .sub(cmd("score").run(|me: &Self, player: Player| {
                        let count = me.scores.edit(|all| {
                            all.push(1);
                            Ok(all.len())
                        })?;
                        player.send(count.to_string())
                    })),
            );
            Ok(Self {
                said: AtomicU32::new(0),
                messages,
                scores: app.saved_or_new("scores")?,
            })
        }
        fn save_dev_state(&self) -> Vec<u8> {
            self.said.load(Ordering::Relaxed).to_le_bytes().to_vec()
        }
        fn restore_dev_state(&mut self, state: &[u8]) {
            if let Ok(bytes) = state.try_into() {
                self.said = AtomicU32::new(u32::from_le_bytes(bytes));
            }
        }
    }
    plugin!(Newer, static_when = test);
}

static ONE_WORLD: Mutex<()> = Mutex::new(());
struct Stage {
    world: Test,
    _guard: MutexGuard<'static, ()>,
}
fn stage(mode: Mode, plugins: &Path) -> Stage {
    let guard = ONE_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let mut builder = Test::builder().mode(mode);
    for id in ["older", "newer"] {
        std::fs::create_dir_all(plugins.join(id)).unwrap();
    }
    unsafe {
        builder.register("older", plugins.join("older"), older::bamboo_plugin_v1);
        builder.register("newer", plugins.join("newer"), newer::bamboo_plugin_v1);
    }
    Stage {
        world: builder.build().unwrap(),
        _guard: guard,
    }
}
impl Stage {
    fn lines(&mut self, player: Fake) -> Vec<String> {
        let output = self.world.take_output(player);
        let lines = output.iter().filter_map(|message| match message {
            Output::SystemMessage { text, .. } => Some(
                text.literal()
                    .filter(|line| !line.is_empty())
                    .map_or_else(|| text.json(), str::to_owned),
            ),
            _ => None,
        });
        lines.collect()
    }
    fn run(&mut self, player: Fake, command: &str) -> Vec<String> {
        self.world.take_output(player);
        assert!(self.world.command(player, command));
        self.world.tick(3);
        self.lines(player)
    }
}

#[test]
fn both_styles_share_a_server() {
    for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
        let dir = tempfile::tempdir().unwrap();
        let mut stage = stage(mode, dir.path());
        let ari = stage.world.join("Ari").unwrap();
        let sam = stage.world.join("Sam").unwrap();
        assert_eq!(stage.run(ari, "/older"), ["older"], "{mode:?}");
        stage.lines(ari);
        assert!(stage.world.chat(ari, "both"));
        stage.world.tick(3);
        let lines = stage.lines(ari);
        for heard in ["older heard it", "newer heard it"] {
            let count = lines.iter().filter(|line| *line == heard).count();
            assert_eq!(count, 1, "{mode:?} {lines:?}");
        }
        // 权限插件说了算，没意见的才看等级。 / The provider decides whatever it has an opinion on.
        assert_eq!(stage.run(ari, "/newer vip"), ["true"]);
        assert_eq!(stage.run(sam, "/newer vip"), ["false"]);
    }
}

#[test]
fn owners_edit_phrases_and_a_mistake_keeps_the_old_text() {
    let dir = tempfile::tempdir().unwrap();
    let mut stage = stage(Mode::Lockstep, dir.path());
    let ari = stage.world.join("Ari").unwrap();
    let file = dir.path().join("newer/lang/en_us.toml");
    let hi = stage.run(ari, "/newer hi");
    assert!(hi[0].contains("Hello") && hi[0].contains("gold"), "{hi:?}");
    // 他的语言里没有的，退到有的那种。 / A phrase missing in their language falls back.
    assert_eq!(stage.run(ari, "/newer only"), ["只有中文"]);
    std::fs::write(&file, "hi = \"Howdy {name}\"").unwrap();
    assert_eq!(stage.run(ari, "/newer reload"), ["reloaded"]);
    assert_eq!(stage.run(ari, "/newer hi"), ["Howdy Ari"]);
    std::fs::write(&file, "hi = \"<gold>Howdy").unwrap();
    assert!(stage.run(ari, "/newer reload")[0].contains("command.failed"));
    assert_eq!(stage.run(ari, "/newer hi"), ["Howdy Ari"]);
    // 重启不覆盖服主改的。 / A restart leaves the owner's file alone.
    drop(stage);
    std::fs::write(&file, "hi = \"Hey {name}\"").unwrap();
    let mut stage = self::stage(Mode::Lockstep, dir.path());
    let ari = stage.world.join("Ari").unwrap();
    assert_eq!(stage.run(ari, "/newer hi"), ["Hey Ari"]);
}

#[test]
fn dev_restarts_carry_state_and_damaged_data_is_set_aside() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join(".dev-state");
    std::fs::create_dir_all(&state).unwrap();
    let scores = dir.path().join("newer/scores.json");
    {
        let mut stage = stage(Mode::Lockstep, dir.path());
        let ari = stage.world.join("Ari").unwrap();
        stage.world.chat(ari, "one");
        stage.world.tick(2);
        assert_eq!(stage.run(ari, "/newer said"), ["1"]);
        assert_eq!(stage.run(ari, "/newer score"), ["1"]);
        std::fs::write(state.join("restarting"), "").unwrap();
    }
    std::fs::write(&scores, "[1, ").unwrap();
    let mut stage = stage(Mode::Lockstep, dir.path());
    let ari = stage.world.join("Ari").unwrap();
    assert_eq!(stage.run(ari, "/newer said"), ["1"]);
    assert_eq!(stage.run(ari, "/newer score"), ["1"], "从空的开始");
    let bad = std::fs::read_to_string(scores.with_extension("json.bad")).unwrap();
    assert_eq!(bad, "[1, ");
}
