//! 1.4 的包装怎么把 Rust 的写法换成契约里的数。 / How the 1.4 wrappers spell Rust values in the contract.
use crate::{
    Api, DataTarget, Entries, Event, EventData, ItemCopy, NameTag, PermissionPlayer, Plugin,
    Registrar, Slot, Status, Tag, TitleTimes, Window, abi, context,
};
use abi::Handle;
use std::{cell::RefCell, sync::OnceLock};

thread_local! { static SEEN: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) }; }
fn saw(what: impl std::fmt::Debug) {
    SEEN.with_borrow_mut(|seen| seen.push(format!("{what:?}")));
}
fn seen() -> Vec<String> {
    SEEN.take()
}

static ENTRIES: OnceLock<Entries> = OnceLock::new();
struct Quiet;
impl Plugin for Quiet {
    fn on_load(registrar: &Registrar) -> Result<Self, Status> {
        assert!(ENTRIES.set(*registrar.api().1).is_ok());
        Ok(Self)
    }
    fn on_permission_query(
        &self,
        player: PermissionPlayer<'_>,
        node: &str,
        _: u64,
    ) -> Result<Option<bool>, Status> {
        assert_eq!(player.dimension, 2);
        Ok(match node {
            "yes" => Some(true),
            "no" => Some(false),
            _ => None,
        })
    }
    fn on_islands_merged(
        &self,
        slot: u64,
        kept: &str,
        dropped: &str,
        user: u64,
    ) -> Result<String, Status> {
        Ok(format!("{slot}{kept}{dropped}{user}"))
    }
    fn on_service_call(&self, caller: &str, request: &str, _: u64) -> Result<String, Status> {
        if request.is_empty() {
            return Err(Status::NOT_FOUND);
        }
        Ok(format!("{caller}:{request}"))
    }
    fn on_chunk(&self, chunk: Option<crate::ChunkCopy<'_>>, user: u64) -> Result<(), Status> {
        saw((chunk.map(|chunk| chunk.position()), user));
        Ok(())
    }
}
mod entry {
    crate::export_plugin!(super::Quiet, static_when = test);
}

/// 真的导出入口里的那组回调，接在一张假表上。 / The exported trampolines behind a fake table.
fn api(table: abi::HostTable) -> Api {
    static LOADED: std::sync::Once = std::sync::Once::new();
    LOADED.call_once(|| {
        extern "C" fn log(_: u8, _: abi::Str) -> Status {
            Status::OK
        }
        extern "C" fn listen(_: u16, _: u8, _: u8, _: Option<abi::ListenerFn>, _: u64) -> Status {
            Status::OK
        }
        let host = abi::HostTable {
            size: size_of::<abi::HostTable>() as u32,
            abi_minor: abi::ABI_MINOR,
            log: Some(log),
            listen: Some(listen),
            ..Default::default()
        };
        let dir = std::env::current_dir().unwrap();
        let info = abi::LoadInfo {
            size: size_of::<abi::LoadInfo>() as u32,
            plugin_dir: abi::Str::borrowed(dir.to_str().unwrap()),
        };
        let descriptor = unsafe { &*entry::bamboo_plugin_v1() };
        let status = unsafe { descriptor.on_load.unwrap()(&host, &info) };
        assert_eq!(status, Status::OK);
    });
    Api(Box::leak(Box::new(table)), ENTRIES.get().unwrap())
}

#[test]
fn a_host_without_the_function_is_too_old() {
    let api = api(abi::HostTable::default());
    assert_eq!(api.online_players().err(), Some(Status::TOO_OLD));
    assert_eq!(api.player_view(1).err(), Some(Status::TOO_OLD));
    assert_eq!(api.remote().err(), Some(Status::TOO_OLD));
    assert_eq!(api.reply("x"), Err(Status::TOO_OLD));
}

#[test]
fn rows_and_text_grow_to_what_the_host_reports() {
    unsafe extern "C" fn dimensions(out: *mut Handle, capacity: u32, count: *mut u32) -> Status {
        saw(capacity);
        unsafe { count.write(100) };
        if capacity < 100 {
            return Status::TOO_SMALL;
        }
        for index in 0..100 {
            unsafe { out.add(index).write(index as u64 * 3) };
        }
        Status::OK
    }
    unsafe extern "C" fn key(_: Handle, out: *mut abi::TextBuffer) -> Status {
        let out = unsafe { &mut *out };
        saw(out.capacity);
        out.len = 700;
        if out.capacity < 700 {
            return Status::TOO_SMALL;
        }
        unsafe { out.ptr.write_bytes(b'k', 700) };
        Status::OK
    }
    let api = api(abi::HostTable {
        dimensions: Some(dimensions),
        dimension_key: Some(key),
        ..Default::default()
    });
    let rows = api.dimensions().unwrap();
    assert_eq!((rows.len(), rows[99]), (100, 297));
    assert_eq!(seen(), ["32", "100"]);
    assert_eq!(api.dimension_key(0).unwrap(), "k".repeat(700));
    assert_eq!(seen(), ["512", "700"]);
}

#[test]
fn absent_values_use_the_markers_of_the_contract() {
    unsafe extern "C" fn flight(_: Handle, allowed: u8, flying: u8, speed: f32) -> Status {
        saw((allowed, flying, speed.is_nan()));
        Status::OK
    }
    unsafe extern "C" fn title(
        _: Handle,
        title: abi::Str,
        subtitle: abi::Str,
        fade_in: i32,
        stay: i32,
        fade_out: i32,
    ) -> Status {
        saw((title.len, subtitle.len, fade_in, stay, fade_out));
        Status::OK
    }
    unsafe extern "C" fn tag(_: Handle, tag: *const abi::NameTag) -> Status {
        let tag = unsafe { tag.as_ref() };
        saw(tag.map(|tag| {
            assert_eq!(tag.size as usize, size_of::<abi::NameTag>());
            let rules = [tag.visibility, tag.collision, tag.see_invisible];
            (tag.prefix.len, tag.color, rules)
        }));
        Status::OK
    }
    unsafe extern "C" fn experience(_: Handle, level: i32, progress: f32) -> Status {
        saw((level, progress));
        Status::OK
    }
    unsafe extern "C" fn respawn(_: Handle, at: *const abi::Location) -> Status {
        saw(unsafe { at.as_ref() }.map(|at| at.y));
        Status::OK
    }
    unsafe extern "C" fn sound(
        _: abi::Location,
        _: abi::Str,
        _: u8,
        _: f32,
        _: f32,
        viewers: *const Handle,
        count: u32,
    ) -> Status {
        saw((viewers.is_null(), count));
        Status::OK
    }
    let api = api(abi::HostTable {
        set_flight: Some(flight),
        title_json: Some(title),
        set_name_tag: Some(tag),
        show_experience: Some(experience),
        respawn: Some(respawn),
        sound_at: Some(sound),
        ..Default::default()
    });
    api.set_flight(1, true, false, None).unwrap();
    api.title_json(1, Some("\"a\""), None, TitleTimes::default())
        .unwrap();
    api.set_name_tag(1, None).unwrap();
    let layer = NameTag {
        color: Some(3),
        see_invisible: Some(true),
        ..Default::default()
    };
    api.set_name_tag(1, Some(layer)).unwrap();
    api.show_experience(1, None, Some(0.5)).unwrap();
    api.respawn(1, None).unwrap();
    let at = abi::Location {
        y: 9.,
        ..Default::default()
    };
    api.respawn(1, Some(at)).unwrap();
    // `None` 是附近的人，空列表是一个都没有。 / `None` means whoever is near, an empty list nobody.
    api.sound_at(at, "a", 0, 1., 1., None).unwrap();
    api.sound_at(at, "a", 0, 1., 1., Some(&[])).unwrap();
    assert_eq!(
        seen(),
        [
            "(1, 0, true)",
            "(3, 0, -1, -1, -1)",
            "None",
            "Some((0, 3, [255, 255, 1]))",
            "(-1, 0.5)",
            "None",
            "Some(9.0)",
            "(true, 0)",
            "(false, 0)",
        ]
    );
}

#[test]
fn windows_replies_and_results_are_spelled_out() {
    unsafe extern "C" fn open(_: Handle, spec: *const abi::WindowSpec, out: *mut i32) -> Status {
        let spec = unsafe { &*spec };
        assert_eq!(spec.size as usize, size_of::<abi::WindowSpec>());
        let slots = unsafe { std::slice::from_raw_parts(spec.slots, spec.count as usize) };
        saw(slots.iter().map(|s| (s.item, s.rule)).collect::<Vec<_>>());
        unsafe { out.write(4) };
        Status::OK
    }
    unsafe extern "C" fn reply(text: abi::Str) -> Status {
        saw(unsafe { text.as_str() }.unwrap());
        Status::OK
    }
    unsafe extern "C" fn run(
        who: Handle,
        level: u8,
        line: abi::Str,
        user: u64,
        done: Option<abi::TaskFn>,
    ) -> Status {
        let line = unsafe { line.as_str() }.unwrap();
        saw((who, level, line, user, done.is_some()));
        Status::OK
    }
    let api = api(abi::HostTable {
        open_window: Some(open),
        reply: Some(reply),
        run_command: Some(run),
        ..Default::default()
    });
    let slots = [Slot::EMPTY, Slot::button(ItemCopy(8))];
    let window = Window {
        title: "\"t\"",
        kind: abi::WINDOW_CHEST,
        flags: 0,
        slots: &slots,
        user: 0,
    };
    assert_eq!(api.open_window(1, window), Ok(4));
    api.reply("a \"b\"\n").unwrap();
    api.run_command(None, 4, "say hi", Some(6)).unwrap();
    api.run_command(Some(3), 0, "me", None).unwrap();
    assert_eq!(
        seen(),
        [
            "[(0, 0), (8, 0)]",
            r#""\"a \\\"b\\\"\\n\"""#,
            r#"(0, 4, "say hi", 6, true)"#,
            r#"(3, 0, "me", 0, false)"#,
        ]
    );
}

#[test]
fn trampolines_reach_the_new_plugin_methods() {
    let entries = api(abi::HostTable::default()).1;
    let subject = abi::PermissionSubject {
        dimension: 2,
        ..Default::default()
    };
    for (node, expected) in [("yes", 1), ("no", 0), ("maybe", abi::PERMISSION_DEFAULT)] {
        let mut answer = 9;
        let node = abi::Str::borrowed(node);
        let status = unsafe { (entries.permission)(&subject, node, 0, &mut answer) };
        assert_eq!((status, answer), (Status::OK, expected));
    }

    let mut bytes = [0u8; 4];
    let mut out = abi::TextBuffer {
        ptr: bytes.as_mut_ptr(),
        capacity: 3,
        len: 0,
    };
    let (a, b) = (abi::Str::borrowed("a"), abi::Str::borrowed("b"));
    let merge = |out: &mut _| unsafe { (entries.merge)(5, a, b, out, 6) };
    assert_eq!(merge(&mut out), Status::TOO_SMALL);
    assert_eq!(out.len, 4);
    out.capacity = 4;
    assert_eq!(merge(&mut out), Status::OK);
    assert_eq!(&bytes, b"5ab6");

    unsafe extern "C" fn answer(output: *mut u8, text: abi::Str) -> Status {
        let text = unsafe { text.as_str() }.unwrap();
        unsafe { output.cast::<String>().write(text.to_owned()) };
        Status::OK
    }
    let mut text = String::new();
    let mut serve = |request| unsafe {
        let output = (&raw mut text).cast();
        (entries.service)(a, abi::Str::borrowed(request), answer, output, 0)
    };
    assert_eq!(serve(""), Status::NOT_FOUND);
    assert_eq!(serve("q"), Status::OK);
    assert_eq!(text, "a:q");

    let view = abi::ChunkView {
        size: size_of::<abi::ChunkView>() as u32,
        z: 7,
        ..Default::default()
    };
    unsafe {
        assert_eq!((entries.chunk)(&view, 1), Status::OK);
        assert_eq!((entries.chunk)(std::ptr::null(), 2), Status::OK);
        let short = 8u32;
        assert_eq!(
            (entries.chunk)((&raw const short).cast(), 3),
            Status::TOO_OLD
        );
    }
    assert_eq!(seen(), ["(Some((0, 7)), 1)", "(None, 2)"]);
}

fn read<T>(record: &mut T) -> Event<'static> {
    unsafe { context::event((record as *mut T).cast()) }.unwrap()
}
fn header<T>(kind: u16, flags: u16) -> abi::EventHeader {
    abi::EventHeader {
        size: size_of::<T>() as u32,
        kind,
        flags,
    }
}

#[test]
fn new_events_carry_their_payload() {
    let changes = [abi::BlockChange::default(); 2];
    let mut event = abi::BlockChanges {
        header: header::<abi::BlockChanges>(abi::BLOCK_CHANGES, 0),
        dimension: 1,
        changes: changes.as_ptr(),
        count: 2,
        ..Default::default()
    };
    let mut parsed = read(&mut event);
    assert!(matches!(parsed.data, EventData::BlockChanges(1, list) if list.len() == 2));
    assert_eq!(parsed.set_cancelled(true), Status::INVALID);

    let mut event = abi::CustomClick {
        header: header::<abi::CustomClick>(abi::CUSTOM_CLICK, 0),
        player: 5,
        id: abi::Str::borrowed("shop:buy"),
        payload: abi::Bytes::borrowed(&[1, 2]),
    };
    let parsed = read(&mut event);
    assert_eq!(parsed.player, 5);
    assert!(matches!(
        parsed.data,
        EventData::CustomClick("shop:buy", [1, 2])
    ));

    for can_cancel in [0, 1] {
        let mut event = abi::RegionCross {
            header: header::<abi::RegionCross>(abi::REGION_CROSS, 0),
            can_cancel,
            ..Default::default()
        };
        let expected = if can_cancel == 1 {
            Status::OK
        } else {
            Status::INVALID
        };
        assert_eq!(read(&mut event).set_cancelled(true), expected);
    }
}

#[test]
fn a_verdict_can_be_lifted_or_reworded() {
    unsafe extern "C" fn reply(text: abi::Str) -> Status {
        saw(unsafe { text.as_str() }.unwrap());
        Status::OK
    }
    unsafe extern "C" fn deny(text: abi::Str) -> Status {
        saw(unsafe { text.as_str() }.unwrap());
        Status::OK
    }
    let api = api(abi::HostTable {
        deny_login_json: Some(deny),
        ..Default::default()
    });
    let mut event = abi::LoginVerdict {
        header: header::<abi::LoginVerdict>(abi::LOGIN_VERDICT, abi::CANCELLED),
        name: abi::Str::borrowed("Steve"),
        verdict: abi::VERDICT_WHITELIST,
        reason: abi::Str::borrowed("\"white\""),
        reply: Some(reply),
        ..Default::default()
    };
    let mut parsed = read(&mut event);
    assert!(parsed.cancelled());
    assert_eq!(parsed.set_cancelled(false), Status::OK);
    assert!(!parsed.cancelled());
    parsed.deny_login("no").unwrap();
    assert!(parsed.cancelled());
    parsed.deny_login_json(api, "{}").unwrap();
    assert_eq!(seen(), [r#""\"no\"""#, r#""{}""#]);
    let mut join = abi::PlayerJoin {
        header: header::<abi::PlayerJoin>(abi::PLAYER_JOIN, 0),
        player: 1,
    };
    let denied = read(&mut join).deny_login_json(api, "{}");
    assert_eq!(denied, Err(Status::INVALID));
}

#[test]
fn lookups_that_find_nothing_are_none() {
    unsafe extern "C" fn ray(
        _: abi::Location,
        _: abi::Location,
        flags: u32,
        out: *mut abi::BlockHit,
    ) -> Status {
        let face = if flags == 0 { -1 } else { 2 };
        unsafe { (*out).face = face };
        Status::OK
    }
    unsafe extern "C" fn dealt(
        target: DataTarget,
        _: f32,
        spec: *const abi::DamageSpec,
        out: *mut f32,
    ) -> Status {
        assert_eq!(
            unsafe { (*spec).size } as usize,
            size_of::<abi::DamageSpec>()
        );
        unsafe { out.write(target.owner as f32) };
        Status::OK
    }
    let api = api(abi::HostTable {
        raycast_block: Some(ray),
        damage: Some(dealt),
        ..Default::default()
    });
    let at = abi::Location::default();
    assert!(api.raycast_block(at, at, 0).unwrap().is_none());
    assert_eq!(api.raycast_block(at, at, 1).unwrap().unwrap().face, 2);
    let hurt = api.damage(DataTarget::player(3), 1., Default::default());
    assert_eq!(hurt, Ok(3.));
}

#[test]
fn entity_data_beyond_the_limit_of_one_item_goes_both_ways() {
    thread_local! { static HELD: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) }; }
    unsafe extern "C" fn get(_: Handle, out: *mut abi::TextBuffer) -> Status {
        HELD.with_borrow(|held| unsafe {
            let out = &mut *out;
            out.len = held.len();
            if held.len() > out.capacity {
                return Status::TOO_SMALL;
            }
            std::ptr::copy_nonoverlapping(held.as_ptr(), out.ptr, held.len());
            Status::OK
        })
    }
    unsafe extern "C" fn put(_: Handle, data: abi::Bytes) -> Status {
        HELD.set(unsafe { data.as_slice() }.unwrap().to_vec());
        Status::OK
    }
    let api = api(abi::HostTable {
        entity_data: Some(get),
        merge_entity_data: Some(put),
        ..Default::default()
    });
    let book = Tag::List(vec![Tag::String("a".repeat(1000)); 100]);
    let data = Tag::Compound(vec![("Items".into(), Tag::List(vec![book; 27]))]);
    api.merge_entity_data(1, &data).unwrap();
    assert!(HELD.with_borrow(Vec::len) > 2 << 20);
    assert!(api.entity_data(1).unwrap() == data);
}

#[test]
fn records_from_an_older_host_read_with_defaults_for_what_came_later() {
    // 1.3 的 `PlayerTeleport` 到 `cause` 为止，后面的内存不是它的。
    // The 1.3 `PlayerTeleport` ends before `cause`; the memory after it is not part of it.
    let mut event = abi::PlayerTeleport {
        header: abi::EventHeader {
            size: std::mem::offset_of!(abi::PlayerTeleport, cause) as u32,
            kind: abi::PLAYER_TELEPORT,
            flags: 0,
        },
        player: 6,
        cause: 99,
        ..Default::default()
    };
    event.to.x = 2.5;
    let mut parsed = read(&mut event);
    assert_eq!(parsed.player, 6);
    assert!(
        matches!(parsed.data, EventData::PlayerTeleport(e) if e.to.x == 2.5 && e.cause == 0),
        "{:?}",
        parsed.data
    );
    assert_eq!(parsed.set_cancelled(true), Status::OK);

    struct Older;
    impl Plugin for Older {
        fn on_load(_: &Registrar) -> Result<Self, Status> {
            Ok(Self)
        }
        fn on_permission_query(
            &self,
            player: PermissionPlayer<'_>,
            _: &str,
            _: u64,
        ) -> Result<Option<bool>, Status> {
            assert_eq!((player.level, player.dimension), (3, 0));
            Ok(Some(true))
        }
    }
    extern "C" fn log(_: u8, _: abi::Str) -> Status {
        Status::OK
    }
    extern "C" fn listen(_: u16, _: u8, _: u8, _: Option<abi::ListenerFn>, _: u64) -> Status {
        Status::OK
    }
    let host = abi::HostTable {
        size: std::mem::offset_of!(abi::HostTable, player_view) as u32,
        abi_minor: 3,
        log: Some(log),
        listen: Some(listen),
        ..Default::default()
    };
    let dir = std::env::current_dir().unwrap();
    let info = abi::LoadInfo {
        size: size_of::<abi::LoadInfo>() as u32,
        plugin_dir: abi::Str::borrowed(dir.to_str().unwrap()),
    };
    let instance = crate::Instance::<Older>::empty();
    let entries = *api(abi::HostTable::default()).1;
    assert_eq!(unsafe { instance.load(&host, &info, entries) }, Status::OK);
    let subject = abi::PermissionSubject {
        level: 3,
        dimension: 99,
        ..Default::default()
    };
    let mut answer = 9;
    let node = abi::Str::borrowed("a.b");
    let status = unsafe { instance.permission(&subject, node, 0, &mut answer) };
    assert_eq!((status, answer), (Status::OK, 1));
}
