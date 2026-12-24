//! 用真的插件把 1.4 加的每个函数调一遍：一份 C 的，照装载动态库的整条路走；一份 Rust 的，走 SDK。
//! 再确认照 1.0–1.3 的头文件写的插件照样装得上。
//!
//! Real plugins call every function 1.4 added: one in C, through the whole path of loading a
//! dynamic library, and one in Rust through the SDK. Plugins written against the 1.0-1.3 headers
//! still load.
use bamboo_plugin::{
    Api, DataTarget, Event, EventData, MapRect, NameTag, Plugin, Registrar, ResourcePack, Slot,
    Status, Tag, TitleTimes, Trade, Window, abi,
};
use mc_bamboo_plugin::{HookTable, Loader};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::Command,
    sync::{Mutex, atomic::AtomicI32, atomic::Ordering},
    time::{Duration, Instant},
};

const ABI: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../mc-bamboo-plugin-abi");
const NEW: usize = 125;

/// 头文件里 1.3 快照没有的函数。 / Functions the header has and the 1.3 snapshot lacks.
fn new_functions() -> BTreeSet<String> {
    let functions = |path: &str| -> Vec<String> {
        let header = std::fs::read_to_string(format!("{ABI}/{path}")).unwrap();
        let table = header.split("struct BambooHostTable {").nth(1).unwrap();
        let table = table.split("} BambooHostTable;").next().unwrap();
        table
            .lines()
            .filter_map(|line| line.trim().strip_suffix(';')?.split_once("Fn "))
            .map(|(_, name)| name.to_owned())
            .collect()
    };
    let old = functions("tests/snapshots/bamboo_plugin_1_3.h");
    let new: BTreeSet<_> = functions("include/bamboo_plugin.h")
        .into_iter()
        .filter(|name| !old.contains(name))
        .collect();
    assert_eq!(new.len(), NEW);
    new
}

/// 回答可以随着各组接上而变，但不会是「崩了」「宿主没有这个函数」或者没见过的数。
/// Answers change as the groups get implemented, but never to a panic, a missing function or an
/// unknown number.
fn sensible(what: &str, status: Status) {
    let known = status.0 <= Status::GONE.0;
    let fine = known && status != Status::PANICKED && status != Status::TOO_OLD;
    assert!(fine, "{what}: {status}");
}

#[cfg(unix)]
mod c {
    use super::*;

    /// 没有 C 编译器的机器上跳过。 / Skipped on machines without a C compiler.
    fn compile(source: &Path, header: &Path, library: &Path) -> bool {
        let compiler = std::env::var("CC").unwrap_or_else(|_| "cc".into());
        let include = tempfile::tempdir().unwrap();
        std::fs::copy(header, include.path().join("bamboo_plugin.h")).unwrap();
        std::fs::create_dir_all(library.parent().unwrap()).unwrap();
        let built = Command::new(&compiler)
            .args([
                "-std=c11", "-Wall", "-Wextra", "-Werror", "-shared", "-fPIC",
            ])
            .arg("-I")
            .arg(include.path())
            .arg(source)
            .arg("-o")
            .arg(library)
            .output();
        match built {
            Ok(output) => {
                let errors = String::from_utf8_lossy(&output.stderr);
                assert!(output.status.success(), "{errors}");
                true
            }
            Err(error) => {
                eprintln!("skipped, no C compiler {compiler}: {error}");
                false
            }
        }
    }

    fn package(root: &Path, id: &str) -> PathBuf {
        let dir = root.join(id);
        std::fs::create_dir(&dir).unwrap();
        let manifest = format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\nabi = 1\n");
        std::fs::write(dir.join("plugin.toml"), manifest).unwrap();
        dir.join("lib")
            .join(mc_bamboo_plugin::TARGET)
            .join(libloading::library_filename(id))
    }

    fn files(folder: &Path) -> Vec<PathBuf> {
        let entries = std::fs::read_dir(folder).unwrap();
        entries
            .flat_map(|entry| {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    files(&path)
                } else {
                    vec![path]
                }
            })
            .collect()
    }

    fn sources() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests")
    }

    #[test]
    fn a_c_plugin_calls_everything_everywhere() {
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct Call {
            name: *const std::ffi::c_char,
            status: Status,
        }
        const PLACES: usize = 4;

        let root = tempfile::tempdir().unwrap();
        let plugins = root.path().join("plugins");
        std::fs::create_dir(&plugins).unwrap();
        let library = package(&plugins, "every_call");
        let header = PathBuf::from(format!("{ABI}/include/bamboo_plugin.h"));
        if !compile(&sources().join("every_call.c"), &header, &library) {
            return;
        }
        let hooks = mc_bamboo_plugin::discover(&plugins).unwrap();
        hooks.enable();
        let mut join = abi::PlayerJoin::default();
        unsafe { hooks.dispatch(&mut join, &mut (), None) };

        // 宿主打开的是缓存里那份。在 Linux 上打开原来的路径会得到另一份映像，表永远是空的。
        // The host opened the copy in its cache. On Linux the original path would give another
        // image, whose table stays empty.
        let name = libloading::library_filename("every_call");
        let opened = files(root.path()).into_iter().find(|path| {
            let file = path.file_name().unwrap().to_string_lossy();
            *path != library && file.ends_with(&*name.to_string_lossy())
        });
        let image = unsafe { libloading::Library::new(opened.unwrap()) }.unwrap();
        let done = unsafe { image.get::<*const [AtomicI32; PLACES]>(b"every_call_done") }.unwrap();
        let done = unsafe { &**done };
        let start = Instant::now();
        while done[PLACES - 1].load(Ordering::Acquire) == 0 {
            assert!(start.elapsed() < Duration::from_secs(20), "background task");
            std::thread::sleep(Duration::from_millis(1));
        }
        hooks.disable();
        let calls = unsafe { image.get::<*const [[Call; NEW]; PLACES]>(b"every_call") }.unwrap();
        let calls = unsafe { &**calls };
        let expected = new_functions();
        for (place, calls) in calls.iter().enumerate() {
            assert_eq!(done[place].load(Ordering::Acquire) as usize, NEW);
            let mut names = BTreeSet::new();
            for call in calls {
                let text = unsafe { std::ffi::CStr::from_ptr(call.name) }
                    .to_str()
                    .unwrap();
                sensible(&format!("place {place}: {text}"), call.status);
                if std::env::var_os("BAMBOO_SHOW_CALLS").is_some() {
                    println!("{place} {} {text}", call.status);
                }
                names.insert(text.split('(').next().unwrap().to_owned());
            }
            assert_eq!(names, expected);
        }
        let plugin = &hooks.plugins()[0];
        assert!(!plugin.disabled());
        assert_eq!(plugin.errors(), 0);
    }

    /// 教程里的 C 例子照原样编出来，装得上，做的事也对。
    /// The C example of the guide builds as it is, loads and does what it says.
    #[test]
    fn the_c_example_loads_and_refuses_spam() {
        let example = PathBuf::from(format!("{ABI}/examples/c"));
        let root = tempfile::tempdir().unwrap();
        let library = package(root.path(), "c_ping");
        std::fs::copy(
            example.join("plugin.toml"),
            root.path().join("c_ping/plugin.toml"),
        )
        .unwrap();
        let header = PathBuf::from(format!("{ABI}/include/bamboo_plugin.h"));
        if !compile(&example.join("ping.c"), &header, &library) {
            return;
        }
        let hooks = mc_bamboo_plugin::discover(root.path()).unwrap();
        assert_eq!(hooks.plugins()[0].abi_minor(), 0);
        assert!(
            hooks
                .commands()
                .iter()
                .any(|command| command.name == "cping")
        );
        hooks.enable();
        for (text, refused) in [("spam", true), ("spam?", false), ("", false)] {
            let mut chat = abi::PlayerChat {
                text: abi::Str::borrowed(text),
                ..Default::default()
            };
            unsafe { hooks.dispatch(&mut chat, &mut (), None) };
            assert_eq!(chat.header.flags & abi::CANCELLED != 0, refused, "{text}");
        }
        assert!(!hooks.plugins()[0].disabled());
        hooks.disable();
    }

    #[test]
    fn plugins_built_against_every_older_header_still_load() {
        let root = tempfile::tempdir().unwrap();
        let headers = [0, 1, 2, 3].map(|minor| {
            let path = format!("{ABI}/tests/snapshots/bamboo_plugin_1_{minor}.h");
            (minor, PathBuf::from(path))
        });
        for (minor, header) in &headers {
            let library = package(root.path(), &format!("since_1_{minor}"));
            if !compile(&sources().join("older.c"), header, &library) {
                return;
            }
        }
        let hooks = mc_bamboo_plugin::discover(root.path()).unwrap();
        let loaded: Vec<_> = hooks
            .plugins()
            .iter()
            .map(|plugin| (plugin.id().to_owned(), plugin.abi_minor()))
            .collect();
        let expected = headers.map(|(minor, _)| (format!("since_1_{minor}"), minor as u16));
        assert_eq!(loaded, expected);
        hooks.enable();
        // 每个都否决了一次破坏，说明它们的监听器和事件布局还对得上。
        // Each vetoes a break, so their listeners and event layouts still fit.
        for block in 0..4u64 {
            let mut event = abi::BlockBreak {
                previous: block,
                ..Default::default()
            };
            unsafe { hooks.dispatch(&mut event, &mut (), None) };
            assert_eq!(event.header.flags & abi::CANCELLED != 0, block == 3);
        }
        assert!(
            hooks
                .plugins()
                .iter()
                .all(|p| !p.disabled() && p.errors() == 0)
        );
        hooks.disable();
    }
}

static CALLS: Mutex<Vec<(String, Status)>> = Mutex::new(Vec::new());

fn note<T>(call: &str, answer: Result<T, Status>) {
    let status = answer.err().unwrap_or(Status::OK);
    CALLS.lock().unwrap().push((call.to_owned(), status));
}
macro_rules! calls {
    ($($receiver:ident.$method:ident($($arg:expr),* $(,)?);)*) => {
        $(note(stringify!($method), $receiver.$method($($arg),*));)*
    };
}

struct Everything(Api);
impl Plugin for Everything {
    fn on_load(registrar: &Registrar) -> Result<Self, Status> {
        registrar.event(abi::PLAYER_JOIN, abi::NORMAL, false, 0)?;
        registrar.command("home", 0, 0)?;
        calls! {
            registrar.listen_in(abi::BLOCK_BREAK, abi::NORMAL, true, 0);
            registrar.watch_blocks(1 << abi::CAUSE_PLAYER);
            registrar.override_command("home");
            registrar.on_islands_merged(1, 0);
        }
        Ok(Self(registrar.api()))
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        assert!(matches!(event.data, EventData::Join));
        let api = self.0;
        let at = abi::Location::default();
        let area = abi::Area {
            max: abi::BlockPos { x: 1, y: 1, z: 1 },
            ..Default::default()
        };
        let who = DataTarget::player(1);
        let uuid = abi::Uuid { high: 1, low: 2 };
        let data = Tag::Compound(Vec::new());
        let stone = 1;
        let cell = abi::BlockWrite::new(abi::BlockPos::default(), stone);
        let item = api.new_item(1, 1)?;
        let trade = Trade {
            first: item,
            second: None,
            result: item,
            max_uses: 1,
            experience: 0,
        };
        let pack = ResourcePack {
            id: uuid,
            url: "https://example.com/pack.zip",
            ..Default::default()
        };
        let window = Window {
            title: "\"w\"",
            kind: abi::WINDOW_ANVIL,
            flags: 0,
            slots: &[Slot::button(item), Slot::EMPTY, Slot::EMPTY],
            user: 0,
        };
        let pixel = MapRect {
            width: 1,
            height: 1,
            ..MapRect::ALL
        };
        calls! {
            api.player_view(1);
            api.player_text(1, abi::PLAYER_TEXT_LANGUAGE);
            api.online_players();
            api.find_player("Steve");
            api.player_by_uuid(uuid);
            api.known_name(uuid);
            api.set_held_slot(1, 0);
            api.set_flight(1, true, true, Some(0.1));
            api.respawn(1, None);
            api.effects(who);
            api.capture_player(1, abi::PART_ALL);
            api.restore_player(1, &[10, 0], abi::PART_ALL, 0);
            api.player_spawn(1);
            api.set_player_spawn(1, None, false);
            api.set_hidden(1, abi::HIDE_BODY);
            api.set_sees_hidden(1, true);
            api.set_name_tag(1, Some(NameTag::default()));
            api.set_tab_order(1, 1);
            api.open_player(uuid, 0);
            api.close_player(1, false);
            api.title_json(1, Some("\"a\""), None, TitleTimes::KEEP);
            api.clear_title(1, true);
            api.action_bar_json(1, "\"a\"");
            api.kick_json(1, "\"a\"");
            api.set_sidebar(1, Some("\"a\""), &["\"b\""]);
            api.show_experience(1, None, None);
            api.show_blocks(1, 0, &[cell]);
            api.particles_at(0, "minecraft:flame", &[abi::ParticlePoint::default()], None, false);
            api.sound_at(at, "minecraft:block.bell.use", abi::SOURCE_BLOCKS, 1., 1., None);
            api.send_resource_pack(1, pack);
            api.remove_resource_pack(1, None);
            api.spawn_entity_data(1, at, 0., 0., &data);
            api.entity_data(1);
            api.merge_entity_data(1, &data);
            api.set_entity_rotation(1, Some(0.), None, None);
            api.damage(who, 1., abi::DamageSpec::default());
            api.push(who, abi::Velocity::default());
            api.raycast_block(at, at, abi::RAY_OUTLINE);
            api.is_free(who, at);
            api.teleport(who, at, 0., 0., abi::TELEPORT_VEHICLE, 0);
            api.mount(who, None);
            api.vehicle_of(who);
            api.passengers_of(1);
            api.leashed_by(who);
            api.give_item(who, item, 1, abi::GIVE_DROP_REST);
            api.take_items(who, item, 1, 0);
            api.count_items(who, item);
            api.drop_item(at, item, None, Some(uuid));
            api.set_cooldown(1, "minecraft:ender_pearl", 20);
            api.cooldown(1, "minecraft:ender_pearl");
            api.give_experience(1, 10);
            api.damage_item(1, 0, 1);
            api.roll_loot("minecraft:chests/igloo_chest", at, 0, None, 0);
            api.event_weapon();
            api.event_item_copy(0);
            api.set_event_item_copies(&[item]);
            api.event_grid(0);
            api.set_event_result(Some(item));
            api.set_event_sign_lines(["\"a\""; 4]);
            api.set_event_vector(abi::Velocity::default());
            api.set_death_outcome(abi::DEATH_KEEP_ITEMS);
            api.chat_recipients(&[1]);
            api.chat_content("\"a\"");
            api.set_event_text("\"a\"");
            api.open_window(1, window);
            api.window_item(1, 1, 0);
            api.set_window_slots(1, 1, &[(0, Slot::EMPTY)]);
            api.window_text(1, 1);
            api.close_window(1, None);
            api.open_merchant(1, "\"a\"", &[trade], 0);
            api.dimension_key(0);
            api.find_dimension("minecraft:overworld");
            api.dimensions();
            api.dimension_info(0);
            api.game_rule(0, "keep_inventory");
            api.set_game_rule(0, "keep_inventory", "true");
            api.world_spawn();
            api.set_world_spawn(abi::SpawnPoint::default());
            api.block_info(stone);
            api.turn_state(stone, 1, 0);
            api.block_entities_in(area);
            api.fill_blocks(area, stone, &[], abi::EDIT_QUIET);
            api.write_area(area, &[stone], abi::EDIT_ALL);
            api.write_blocks(0, &[cell], abi::EDIT_QUIET);
            api.capture_structure(area, true);
            api.decode_structure(&[10, 0]);
            api.encode_structure(1);
            api.structure_info(1);
            api.free_structure(1);
            api.place_structure(1, abi::PlaceSpec::default(), 0);
            api.set_biome(area, 0);
            api.when_loaded(0, 0, 0, 1, 20, 0);
            api.when_loaded_and_hold(0, 0, 0, 1, 20, 0);
            api.acquire_chunk_ticket_at(0, 0, 0, 1, abi::TICKET_LOAD, true);
            api.chunk_tickets();
            api.watch_region(area, abi::WATCH_CROSSING, 0);
            api.unwatch_region(1);
            api.create_map();
            api.paint_map(0, pixel, &[4]);
            api.send_map(1, 0, pixel, &[4]);
            api.island_time_left();
            api.server_metrics();
            api.world_directory();
            api.read_chunk(0, 0, 0, abi::READ_FROM_DISK, 0);
            api.regenerate_chunk(0, 0, 0, 0);
            api.reply("hello");
            api.reply_json("\"hello\"");
            api.sender_info();
            api.run_command(None, 4, "say hi", Some(1));
            api.permission_node_at(0);
            api.refresh_commands(None);
            api.share_currency("coins", "*");
            api.currency_top("coins", 0, 10);
            api.sync_currency("coins");
            api.provide_call("shop.price", 1, 0);
            api.call_service("shop.price", 1, "diamond");
            api.remote();
            api.run_together(&[uuid], 0, 0);
            api.retire_reason();
            api.last_error();
        }
        // 这几个有自己的门：拒绝登录要在登录事件里，从别的线程回来要先有句柄。
        // These have their own door: refusing a login needs a login event, coming back from
        // another thread needs a handle.
        assert_eq!(event.deny_login_json(api, "\"a\""), Err(Status::INVALID));
        Ok(())
    }
    /// 上面调的就是自己发布的这个。 / The call above reaches this very plugin.
    fn on_service_call(&self, caller: &str, request: &str, _: u64) -> Result<String, Status> {
        assert_eq!((caller, request), ("everything", "diamond"));
        Ok("5".into())
    }
}
bamboo_plugin::export_plugin!(Everything);

#[test]
fn a_rust_plugin_calls_everything_through_the_sdk() {
    let root = tempfile::tempdir().unwrap();
    let mut loader = Loader::default();
    unsafe { loader.register("everything", root.path(), bamboo_plugin_v1()) }.unwrap();
    let hooks: HookTable = loader.freeze().unwrap();
    hooks.enable();
    let mut join = abi::PlayerJoin::default();
    unsafe { hooks.dispatch(&mut join, &mut (), None) };
    let plugin = &hooks.plugins()[0];
    assert!(!plugin.disabled(), "{:?}", plugin.failure());
    assert_eq!(plugin.last_error(), "");
    hooks.disable();

    let calls = std::mem::take(&mut *CALLS.lock().unwrap());
    let mut called = BTreeSet::new();
    for (name, status) in calls {
        sensible(&name, status);
        called.insert(name);
    }
    let missing: Vec<_> = new_functions()
        .into_iter()
        .filter(|name| !called.contains(name))
        .collect();
    assert_eq!(
        missing,
        ["deny_login_json", "remote_log", "remote_schedule"]
    );
}
