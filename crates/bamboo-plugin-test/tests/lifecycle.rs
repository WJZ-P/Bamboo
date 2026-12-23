//! 出错、停用、关服、再开。回调返回错误只算那一次没做成；panic 才停用，关服时照样给一次
//! `on_disable`，同一个进程里再开也能装回来。
//! Errors, disabling, shutdown and reloading. A returned error fails that call only. A panic
//! disables the plugin, which still gets `on_disable` at shutdown and loads again in the same
//! process.
use bamboo_plugin::{Api, Event, Plugin, Registrar, Status, abi};
use bamboo_plugin_test::{Mode, Output, Player, World};
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

static TICKS: AtomicU32 = AtomicU32::new(0);
static CLOSED: AtomicU32 = AtomicU32::new(0);

struct Clumsy(Api);
impl Plugin for Clumsy {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.command("oops", 0, 0)?;
        reg.event(abi::PLAYER_CHAT, abi::NORMAL, false, 0)?;
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        let plan = abi::TaskPlan {
            kind: abi::TASK_GLOBAL,
            delay: 1,
            period: 1,
            ..Default::default()
        };
        self.0.schedule(plan, 0).err().unwrap_or(Status::OK)
    }
    fn on_disable(&self) -> Status {
        CLOSED.fetch_add(1, SeqCst);
        Status::OK
    }
    fn on_command(&self, player: u64, args: &str, _: u64) -> Result<(), Status> {
        match args {
            "panic" => panic!("on purpose"),
            "ok" => self.0.message(player, "fine"),
            _ => self.0.title(0, "", ""),
        }
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        event.set_cancelled(true);
        Err(Status::NOT_FOUND)
    }
    fn on_task(&self, _: u64, _: u64) -> Result<(), Status> {
        TICKS.fetch_add(1, SeqCst);
        Err(Status::UNAVAILABLE)
    }
}
bamboo_plugin::export_plugin!(Clumsy, static_when = test);

fn heard(w: &mut World, player: Player, command: &str) -> Vec<String> {
    assert!(w.command(player, command));
    w.tick(3);
    w.take_output(player)
        .into_iter()
        .filter_map(|o| match o {
            Output::SystemMessage { text, .. } => Some(text.json()),
            _ => None,
        })
        .collect()
}

#[test]
fn errors_fail_one_call_and_a_panicked_plugin_still_closes() {
    let root = tempfile::tempdir().unwrap();
    for (round, mode) in [Mode::Lockstep, Mode::ParallelIslands(2)]
        .into_iter()
        .enumerate()
    {
        let mut b = World::builder().mode(mode);
        unsafe { b.register("clumsy", root.path(), bamboo_plugin_v1) };
        let mut w = b.build().unwrap();
        let player = w.join("Alex").unwrap();
        w.tick(5);
        w.take_output(player);

        let told = heard(&mut w, player, "oops");
        assert!(
            told.iter().any(|text| text.contains("command.failed")),
            "{told:?}"
        );
        let before = TICKS.load(SeqCst);
        w.tick(5);
        assert!(
            TICKS.load(SeqCst) >= before + 4,
            "the repeating task stopped"
        );

        w.take_events();
        assert!(w.chat(player, "hello"));
        w.tick(3);
        let chats: Vec<_> = w
            .take_events()
            .into_iter()
            .filter(|e| e.kind == abi::PLAYER_CHAT)
            .collect();
        // 取消在出错之前就定了，照算。 / The veto preceded the error and stands.
        assert!(
            !chats.is_empty() && chats.iter().all(|e| e.cancelled),
            "{chats:?}"
        );
        assert!(
            heard(&mut w, player, "oops ok")
                .iter()
                .any(|t| t.contains("fine"))
        );

        heard(&mut w, player, "oops panic");
        let before = TICKS.load(SeqCst);
        w.tick(5);
        assert_eq!(
            TICKS.load(SeqCst),
            before,
            "a disabled plugin keeps no task"
        );
        drop(w);
        assert_eq!(CLOSED.load(SeqCst), round as u32 + 1);
    }
}

mod town {
    //! 中文命令名，和关服时的离服通知。 / Chinese command names, and leaves reported at shutdown.
    use super::*;
    use bamboo_plugin::{ArgumentKind, Arguments, CommandNode, CommandScope};
    use std::sync::Mutex;

    pub static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

    struct Town(Api);
    impl Plugin for Town {
        fn on_load(reg: &Registrar) -> Result<Self, Status> {
            let node = |parent, name, kind, execute| CommandNode {
                parent,
                name,
                kind,
                level: 0,
                execute,
                suggest: None,
            };
            let tree = [
                node(None, "领地", ArgumentKind::Literal, None),
                node(Some(0), "列表", ArgumentKind::Literal, None),
                node(Some(1), "页码", ArgumentKind::Integer(1, 9), Some(0)),
            ];
            assert_eq!(
                reg.command("has space", 0, 0),
                Err(Status::INVALID),
                "a name is one word"
            );
            reg.command_tree(CommandScope::Sender, &tree)?;
            for kind in [abi::PLAYER_QUIT, abi::WORLD_SAVE] {
                reg.event(kind, abi::NORMAL, false, 0)?;
            }
            Ok(Self(reg.api()))
        }
        fn on_disable(&self) -> Status {
            SEEN.lock().unwrap().push("disable".into());
            Status::OK
        }
        fn on_parsed_command(
            &self,
            player: u64,
            args: Arguments<'_>,
            _: u64,
        ) -> Result<(), Status> {
            let page = args.integer("页码")?;
            self.0.message(player, &format!("第 {page} 页"))
        }
        fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
            let line = match event.data {
                bamboo_plugin::EventData::Quit => {
                    // 关服时也还碰得到这名玩家。 / Still reachable while shutting down.
                    assert!(self.0.player(event.player)?.uuid != abi::Uuid::default());
                    format!("quit {}", self.0.player_name(event.player)?)
                }
                _ => "save".into(),
            };
            SEEN.lock().unwrap().push(line);
            Ok(())
        }
    }
    bamboo_plugin::export_plugin!(Town, static_when = test);
}

#[test]
fn chinese_command_names_work_and_shutdown_reports_everyone_leaving_first() {
    let root = tempfile::tempdir().unwrap();
    for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
        let mut b = World::builder().mode(mode);
        unsafe { b.register("town", root.path(), town::bamboo_plugin_v1) };
        let mut w = b.build().unwrap();
        let ann = w.join("Ann").unwrap();
        w.join("Ben").unwrap();
        w.tick(3);
        for command in ["领地 列表 2", "town:领地 列表 2"] {
            let told = heard(&mut w, ann, command);
            assert!(told.iter().any(|t| t.contains("第 2 页")), "{told:?}");
        }
        assert!(w.leave(ann));
        w.tick(3);
        drop(w);
        let seen = std::mem::take(&mut *town::SEEN.lock().unwrap());
        assert_eq!(seen, ["quit Ann", "quit Ben", "save", "disable"]);
    }
}
