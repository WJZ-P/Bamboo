//! 回调出错时，日志写明是哪个宿主函数、为什么。
//! When a callback fails, the log names the host function and the reason.
use bamboo_plugin::{
    Api, Compound, DataTarget, ItemCopy, PersistentKey, Plugin, Registrar, Status, Tag, abi,
};
use bamboo_plugin_test::{Mode, World};
use std::{io, sync::Mutex};

static LOG: Mutex<String> = Mutex::new(String::new());
struct Capture;
impl io::Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        LOG.lock()
            .unwrap()
            .push_str(&String::from_utf8_lossy(bytes));
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

const LIST: PersistentKey<Vec<Tag>> = PersistentKey::new("saved");
const SAVED: PersistentKey<Compound> = PersistentKey::new("saved");

static STALE: Mutex<Option<ItemCopy>> = Mutex::new(None);

struct Clumsy(Api);
impl Plugin for Clumsy {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for name in [
            "json", "part", "state", "lookup", "field", "own", "handled", "kind", "text", "deep",
            "console", "earlier", "channel", "stale",
        ] {
            reg.command(name, 0, name.len() as u64)?;
        }
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        // 留到别的回调里用，那时已经过期。 / Kept for a later callback, where it has expired.
        let item = self.0.new_item(1, 1).unwrap();
        *STALE.lock().unwrap() = Some(item);
        Status::OK
    }
    fn on_command(&self, player: u64, step: &str, _: u64) -> Result<(), Status> {
        let api = self.0;
        // 做成了的不留痕迹。 / Calls that succeed leave no trace.
        api.player_name(player)?;
        match step {
            "json" => api.message_json(player, r#"{"text":"a",}"#),
            "part" => api.message_json(player, r#"{"text":"a","extra":[{"tekst":"b"}]}"#),
            "state" => api.parse_state("minecraft:oak_log[axis=w]").map(drop),
            "lookup" => api
                .registry_id(abi::REGISTRY_ITEM, "minecraft:dimond")
                .map(drop),
            "field" => api.set_food(
                player,
                abi::Food {
                    level: 21,
                    saturation: 0.,
                },
            ),
            "kind" => {
                let target = DataTarget::player(player);
                LIST.set(api, target, &vec![Tag::Int(1)])?;
                PersistentKey::<i32>::new("saved")
                    .get(api, target)
                    .map(drop)
            }
            "text" => {
                let effect = |id: String| Tag::Compound(vec![("id".into(), Tag::String(id))]);
                let effects = ["a".into(), "b".into(), "x".repeat(70_000)].map(effect);
                let saved = vec![("effects".into(), Tag::List(effects.into()))];
                SAVED.set(api, DataTarget::player(player), &saved)
            }
            "deep" => {
                let deep = (0..450).fold(Vec::new(), |inner, _| {
                    vec![("in".to_owned(), Tag::Compound(inner))]
                });
                SAVED.set(api, DataTarget::player(player), &deep)
            }
            // 缓冲第一次不够大不算失败，盖不住前面真正的那个。
            // A buffer too short at first is no failure and does not hide the real one.
            "earlier" => {
                let long = PersistentKey::<String>::new("long");
                let target = DataTarget::player(player);
                long.set(api, target, &"x".repeat(4000))?;
                let failed = api.parse_state("minecraft:nothing");
                long.get(api, target)?;
                failed.map(drop)
            }
            "console" => api.player(0).map(drop),
            "channel" => {
                let undeclared = "clumsy:undeclared";
                let sent = api.send_payload(player, undeclared, b"");
                assert_eq!(sent, Err(Status::NOT_OWNED));
                api.player_channel(player, undeclared).map(drop)
            }
            "stale" => {
                let item = STALE.lock().unwrap().unwrap();
                assert_eq!(item.set_count(api, 2), Err(Status::NO_CONTEXT));
                assert_eq!(item.encode(api), Err(Status::NO_CONTEXT));
                item.info(api).map(drop)
            }
            "own" => Err(Status::REFUSED),
            _ => {
                let _ = api.parse_state("minecraft:nothing");
                Ok(())
            }
        }
    }
}
bamboo_plugin::export_plugin!(Clumsy, static_when = test);

#[test]
fn a_failed_callback_names_the_call_and_the_reason() {
    tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(|| Capture)
        .init();
    let root = tempfile::tempdir().unwrap();
    for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
        for (step, expected) in [
            (
                "json",
                Some(
                    "message returned INVALID: bad text component JSON: trailing comma at line 1 column 13",
                ),
            ),
            (
                "part",
                Some("message returned INVALID: not a text component: "),
            ),
            (
                "state",
                Some("parse_state returned INVALID: minecraft:oak_log has no property axis=w"),
            ),
            (
                "lookup",
                Some("registry_id returned NOT_FOUND: minecraft:dimond is not registered"),
            ),
            ("field", Some("set_food returned INVALID: food is 0 to 20")),
            (
                "own",
                Some("last_failed_call=\"none, the plugin returned this error itself\""),
            ),
            (
                "kind",
                Some("persistent_get returned INVALID: saved is of the kind list, not int"),
            ),
            (
                "text",
                Some("saved.effects[2].id cannot be stored: a string or a key takes at most"),
            ),
            (
                "deep",
                Some("persistent_set returned INVALID: saved.in.in.in"),
            ),
            (
                "earlier",
                Some("parse_state returned NOT_FOUND: there is no block"),
            ),
            (
                "console",
                Some("player_info returned NOT_OWNED: handle 0 is no player; commands from the"),
            ),
            (
                "channel",
                Some("player_channel returned NOT_OWNED: this plugin did not register channel"),
            ),
            ("stale", Some("item_info returned NO_CONTEXT: item ")),
            ("handled", None),
        ] {
            // 每一步都用新的世界，这样日志间隔不会压下后面几条。
            // A fresh world for each step, so log spacing never holds back a later line.
            let mut b = World::builder().mode(mode);
            unsafe { b.register("clumsy", root.path(), bamboo_plugin_v1) };
            let mut w = b.build().unwrap();
            let player = w.join("Alex").unwrap();
            w.tick(3);
            LOG.lock().unwrap().clear();
            assert!(w.command(player, &format!("{step} {step}")));
            w.tick(3);
            let log = LOG.lock().unwrap().clone();
            match expected {
                Some(text) => assert!(log.contains(text), "{step}: {log}"),
                None => assert!(!log.contains("returned an error"), "{log}"),
            }
        }
    }
}
