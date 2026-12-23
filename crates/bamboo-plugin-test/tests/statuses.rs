//! 每个宿主函数在各种回调里收到各种参数，返回的错误码都在速查表里写过。参数按契约里的类型随机
//! 拼，新加的函数自动算进来。
//!
//! Every host function gets all sorts of arguments in all sorts of callbacks, and only returns
//! codes the reference lists for it. Arguments are drawn by their contract types, so new
//! functions are covered on their own.
include!("../../mc-bamboo-plugin-abi/src/contract.rs");

use bamboo_plugin::{Api, Event, EventData, PermissionPlayer, Plugin, Registrar, Status, abi};
use bamboo_plugin_test::{Mode, World};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    mem::MaybeUninit,
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering::SeqCst},
    },
};

type Seen = BTreeMap<&'static str, BTreeSet<&'static str>>;
static SEEN: Mutex<Seen> = Mutex::new(BTreeMap::new());
/// 宿主刚给出的数，多半是句柄，拿来再传回去。 / Values the host just gave out, mostly handles.
static GIVEN: Mutex<Vec<u64>> = Mutex::new(Vec::new());
static TABLE: Mutex<Option<abi::HostTable>> = Mutex::new(None);
/// 各种回调里各撞过几轮。 / Rounds made in each kind of callback.
static ROUNDS: [AtomicU32; 7] = [const { AtomicU32::new(0) }; 7];

/// 哪个函数返回之前进来过哪些回调。 / The callbacks that ran before each function returned.
static INSIDE: Mutex<Seen> = Mutex::new(BTreeMap::new());

thread_local! {
    /// 正停在哪个宿主函数里。 / The host function this thread is inside.
    static CALLING: Cell<Option<&'static str>> = const { Cell::new(None) };
    static STATE: Cell<u64> = const { Cell::new(0x9E37_79B9_7F4A_7C15) };
    static OUTPUTS: Cell<Vec<*const u64>> = const { Cell::new(Vec::new()) };
}
fn roll(sides: usize) -> usize {
    let mut state = STATE.get();
    state ^= state << 13;
    state ^= state >> 7;
    state ^= state << 17;
    STATE.set(state);
    (state >> 16) as usize % sides
}
fn pick<T: Copy>(from: &[T]) -> T {
    from[roll(from.len())]
}

/// 一次能传的元素数，指针后面真的有这么多。 / Elements behind every pointer, the most a count says.
const ROOM: usize = 48;

/// 随机的一个参数。 / One random argument.
trait Draw {
    fn draw() -> Self;
}
macro_rules! draws {
    ($($ty:ty: $value:expr;)*) => {$(
        impl Draw for $ty {
            fn draw() -> Self {
                $value
            }
        }
    )*};
}
draws! {
    u8: if roll(8) == 0 { 255 } else { roll(10) as u8 };
    u16: roll(230) as u16;
    // 紧跟着指针的数目，不能比真有的多。 / Counts follow pointers and must stay truthful.
    u32: roll(ROOM + 1) as u32;
    usize: roll(ROOM + 1);
    i32: match roll(8) {
        0 => pick(&[-1, i32::MIN, i32::MAX, 98, 99, 101, 6000, 30_000_000]),
        1 | 2 => roll(400) as i32 - 64,
        _ => roll(48) as i32 - 8,
    };
    i64: pick(&[-1, 0, 1, 2, 5, 20, 100, i64::MIN, i64::MAX]);
    u64: match roll(6) {
        0 | 1 => roll(4) as u64,
        2 => pick(&[u64::MAX, 987_654, 1 << 40]),
        _ => {
            let given = GIVEN.lock().unwrap();
            if given.is_empty() { 1 } else { pick(&given) }
        }
    };
    f32: pick(&[-1., 0., 0.5, 1., 3., 20., 1e9, f32::NAN, f32::INFINITY]);
    f64: match roll(8) {
        0 => pick(&[-1e9, 1e9, f64::NAN, f64::INFINITY]),
        1 => pick(&[0., 0.5, 1., 1024.]),
        _ => roll(80) as f64 - 16.,
    };
    abi::Str: {
        let text: &'static [u8] = pick(&[
            b"", b"a", b"stone", b"minecraft:stone", b"minecraft:diamond", b"minecraft:cow",
            b"minecraft:zombie", b"minecraft:speed", b"minecraft:oak_log[axis=x]", b"minecraft:logs",
            b"{\"text\":\"hi\"}", b"{\"type\":\"minecraft:notice\",\"title\":\"hi\"}", b"{broken",
            b"minecraft:custom_name", b"minecraft:generic.scale", b"minecraft:scale", b"statuses", b"statuses:key",
            b"statuses:channel", b"coin", b"service", b"demo.node", b"no such thing", b"\xff\xfe",
            b"minecraft:flame",
        ]);
        if roll(24) == 0 {
            abi::Str { ptr: std::ptr::null(), len: roll(2) }
        } else {
            abi::Str { ptr: text.as_ptr(), len: text.len() }
        }
    };
    abi::Bytes: {
        let bytes: &'static [u8] = pick(&[b"", b"\0", b"\x0a\0", b"\x0a\x03\0\x01a\x01\0", b"\x01\x01\0", b"plain"]);
        abi::Bytes { ptr: bytes.as_ptr(), len: bytes.len() }
    };
}
/// 指针要么是空的，要么指着 [`ROOM`] 个能读能写的元素。进程结束才还，插件说不准会留多久。
/// Pointers are null or point at [`ROOM`] readable and writable elements, never freed.
fn room<T>(fill: impl Fn() -> T) -> *mut T {
    if roll(24) == 0 {
        return std::ptr::null_mut();
    }
    let items: Vec<T> = (0..ROOM).map(|_| fill()).collect();
    Vec::leak(items).as_mut_ptr()
}
impl<T: Draw> Draw for *const T {
    fn draw() -> Self {
        room(T::draw)
    }
}
impl<T: Draw> Draw for *mut T {
    fn draw() -> Self {
        let out = room(T::draw);
        if size_of::<T>() >= 8 && align_of::<T>() == 8 && !out.is_null() {
            let mut outputs = OUTPUTS.take();
            outputs.push(out.cast_const().cast());
            OUTPUTS.set(outputs);
        }
        out
    }
}
impl Draw for *mut core::ffi::c_void {
    fn draw() -> Self {
        std::ptr::null_mut()
    }
}
/// 任务和回执的回调给一个什么都不做的，别的一律不给，登记类的函数因此只会说参数不对。
/// Tasks and receipts get a callback that does nothing. Others never do, so registrations only ever
/// complain about it.
impl<F: 'static> Draw for Option<F> {
    fn draw() -> Self {
        unsafe extern "C" fn nothing(_: abi::Handle, _: u64) -> Status {
            Status::OK
        }
        let call: Option<abi::TaskFn> = (roll(4) != 0).then_some(nothing);
        (&call as &dyn std::any::Any)
            .downcast_ref::<Self>()
            .and_then(|call| unsafe { std::ptr::read(call) })
    }
}

trait Call {
    fn call(self) -> Status;
}
macro_rules! callable {
    ($($arg:ident)*) => {
        impl<$($arg: Draw),*> Call for unsafe extern "C" fn($($arg),*) -> Status {
            fn call(self) -> Status {
                unsafe { self($($arg::draw()),*) }
            }
        }
    };
}
callable!();
callable!(A);
callable!(A B);
callable!(A B C);
callable!(A B C D);
callable!(A B C D E);
callable!(A B C D E F);
callable!(A B C D E F G);
callable!(A B C D E F G H);
callable!(A B C D E F G H I);

mod by_type {
    use super::*;
    macro_rules! number {
        ($($t:tt)*) => {};
    }
    macro_rules! status {
        ($($t:tt)*) => {};
    }
    macro_rules! alias {
        ($($t:tt)*) => {};
    }
    macro_rules! callback {
        ($($t:tt)*) => {};
    }
    macro_rules! record {
        ($(#[$d:meta])* HostTable { $($(#[$f:meta])* $field:ident: $ty:ty),* $(,)? }) => {
            /// 每个函数都撞一次。 / Calls every function once.
            pub fn every(table: &abi::HostTable) {
                $(record!(@call table $field: $ty);)*
            }
        };
        (@call $table:ident size: $ty:ty) => {};
        (@call $table:ident abi_minor: $ty:ty) => {};
        (@call $table:ident $field:ident: $ty:ty) => {
            note(stringify!($field), || $table.$field.unwrap().call());
        };
        ($(#[$d:meta])* Str $body:tt) => {};
        ($(#[$d:meta])* Bytes $body:tt) => {};
        ($(#[$d:meta])* $name:ident { $($(#[$f:meta])* $field:ident: $ty:ty),* $(,)? }) => {
            impl Draw for abi::$name {
                fn draw() -> Self {
                    Self { $($field: Draw::draw()),* }
                }
            }
        };
    }
    records!();
}

fn note(name: &'static str, call: impl FnOnce() -> Status) {
    drop(OUTPUTS.take());
    let outer = CALLING.replace(Some(name));
    let status = call();
    CALLING.set(outer);
    let mut seen = SEEN.lock().unwrap();
    let codes = seen.entry(name).or_default();
    if status == Status::OK {
        let mut given = GIVEN.lock().unwrap();
        for value in OUTPUTS.take() {
            given.push(unsafe { value.cast::<MaybeUninit<u64>>().read().assume_init() });
        }
        let extra = given.len().saturating_sub(64);
        given.drain(..extra);
    } else {
        codes.insert(status.name().unwrap_or("unknown"));
    }
}

/// 进了一个回调；停在宿主函数里就记下来。 / Entered a callback, perhaps from inside a host function.
fn entered(callback: &'static str) {
    if let Some(name) = CALLING.get() {
        INSIDE
            .lock()
            .unwrap()
            .entry(name)
            .or_default()
            .insert(callback);
    }
}

/// 在这种回调里撞 `limit` 轮为止。 / Makes at most `limit` rounds in this kind of callback.
fn rounds(kind: usize, limit: u32, each: u32) {
    let table = TABLE.lock().unwrap().unwrap();
    for _ in 0..each {
        if ROUNDS[kind].fetch_add(1, SeqCst) < limit {
            by_type::every(&table);
        }
    }
}
fn effort() -> u32 {
    std::env::var("BAMBOO_STATUS_ROUNDS").map_or(12, |n| n.parse().unwrap())
}

struct Statuses(Api);
impl Plugin for Statuses {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.command("statuses", 0, 0)?;
        for kind in 0..abi::EVENT_COUNT as u16 {
            // 这几种不在世界里。 / These are outside the world.
            if !matches!(
                kind,
                abi::PRE_LOGIN | abi::LOGIN_VERDICT | abi::SERVER_LIST_PING
            ) {
                reg.event(kind, abi::NORMAL, false, 0)?;
            }
        }
        reg.permission_provider(0)?;
        rounds(0, effort(), 4);
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        rounds(1, effort(), 4);
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let text = format!("{:?}", event.data);
        let name = text.split([' ', '(']).next().unwrap();
        entered(name.to_owned().leak());
        if matches!(
            event.data,
            EventData::Join
                | EventData::MoveBlock(_)
                | EventData::EntitySpawn(_)
                | EventData::EntityHurt(_)
                | EventData::PlayerHurt(_)
        ) {
            rounds(2, effort() * 3, 1);
        }
        Ok(())
    }
    fn on_permission(&self, _: PermissionPlayer<'_>, _: &str, _: u64) -> Result<bool, Status> {
        entered("on_permission");
        Ok(true)
    }
    fn on_command(&self, player: u64, _: &str, _: u64) -> Result<(), Status> {
        let api = self.0;
        {
            let mut given = GIVEN.lock().unwrap();
            given.clear();
            given.push(player);
        }
        let mut here = api.player(player)?;
        let kind = api.registry_id(abi::REGISTRY_ENTITY_TYPE, "minecraft:zombie")?;
        here.y += 2.;
        let at = abi::Location {
            dimension: here.dimension,
            x: here.x,
            y: here.y,
            z: here.z,
        };
        for _ in 0..4 {
            if let Ok(mob) = api.spawn_entity(kind, at) {
                GIVEN.lock().unwrap().push(mob);
            }
        }
        api.run_global(1, 4)?;
        api.run_exclusive(2, 5)?;
        rounds(3, u32::MAX, 2);
        Ok(())
    }
    fn on_task(&self, _: u64, kind: u64) -> Result<(), Status> {
        // 撞的时候也会排任务，编号随机，只认自己排的两件。
        // The calls schedule tasks too; only the two of our own are rounds.
        if matches!(kind, 4 | 5) {
            rounds(kind as usize, u32::MAX, 2);
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Statuses, static_when = test);

#[test]
fn host_functions_return_only_the_codes_the_reference_lists() {
    let root = tempfile::tempdir().unwrap();
    // 函数表从一次普通装载里抄。 / The table is copied out of an ordinary load.
    unsafe extern "C" fn copy(host: *const abi::HostTable, _: *const abi::LoadInfo) -> Status {
        *TABLE.lock().unwrap() = Some(unsafe { host.read() });
        Status::OK
    }
    extern "C" fn nothing() -> Status {
        Status::OK
    }
    extern "C" fn copier() -> *const abi::PluginDescriptor {
        static DESCRIPTOR: abi::PluginDescriptor = abi::PluginDescriptor {
            size: size_of::<abi::PluginDescriptor>() as u32,
            abi_major: abi::ABI_MAJOR,
            abi_minor: abi::ABI_MINOR,
            on_load: Some(copy),
            on_enable: Some(nothing),
            on_disable: Some(nothing),
        };
        &DESCRIPTOR
    }
    for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
        let mut b = World::builder().mode(mode);
        unsafe {
            b.register("copier", root.path(), copier);
            b.register("statuses", root.path(), bamboo_plugin_v1);
        }
        let mut w = b.build().unwrap();
        for round in 0..effort() {
            let player = w.join(&format!("Alex{}", round % 3)).ok();
            w.tick(3);
            if let Some(player) = player {
                w.command(player, "statuses");
                w.tick(4);
                w.leave(player);
            }
            w.tick(2);
        }
    }
    // 不在任何回调里。 / Outside every callback.
    rounds(6, 2, 2);

    let seen = std::mem::take(&mut *SEEN.lock().unwrap());
    if std::env::var_os("BAMBOO_STATUS_DUMP").is_some() {
        for (name, codes) in &seen {
            println!(
                "{name} {}",
                codes.iter().copied().collect::<Vec<_>>().join(" ")
            );
        }
        for (name, callbacks) in &*INSIDE.lock().unwrap() {
            println!("INSIDE {name} {callbacks:?}");
        }
    }
    let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/plugin-reference.md");
    let Ok(docs) = std::fs::read_to_string(docs) else {
        // 打包出去的 SDK 不带这份文档。 / The exported SDK does not carry this document.
        return;
    };
    let listed = listed(&docs);
    let unfinished = unfinished(&docs);
    let old = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../mc-bamboo-plugin-abi/tests/snapshots/bamboo_plugin_1_3.h");
    let old = std::fs::read_to_string(old).unwrap();
    let mut wrong = Vec::new();
    for (name, codes) in &seen {
        let Some(listed) = listed.get(*name) else {
            wrong.push(format!("{name} is not in the tables"));
            continue;
        };
        // 1.4 起缓冲不够是 TOO_SMALL，TOO_OLD 只说真的太旧，要写进表里。
        // From 1.4 on a short buffer is TOO_SMALL; TOO_OLD is for what is too old and gets listed.
        let short = if old.contains(&format!("Fn {name};")) {
            "TOO_OLD"
        } else {
            "TOO_SMALL"
        };
        let everywhere = ["INVALID", "NO_CONTEXT", short];
        for code in codes.iter().filter(|code| !everywhere.contains(code)) {
            if *code == "UNAVAILABLE" && unfinished.contains(*name) {
                continue;
            }
            if !listed.contains(*code) {
                wrong.push(format!("{name} returned {code}, which is not listed"));
            }
        }
    }
    for name in listed
        .keys()
        .filter(|name| !seen.contains_key(name.as_str()))
    {
        wrong.push(format!("{name} is no host function"));
    }
    assert!(wrong.is_empty(), "docs/plugin-reference.md: {wrong:#?}");

    // 教程那张「返回之前会进来哪些回调」的表没有漏的。
    // The tutorial's table of callbacks that run before a function returns misses none.
    let guide = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/plugin-guide.md");
    let guide = std::fs::read_to_string(guide).unwrap();
    let (_, section) = guide.split_once("### 别拿着自己的锁调宿主").unwrap();
    let rows: Vec<_> = section
        .lines()
        .skip_while(|line| !line.starts_with("| `"))
        .take_while(|line| line.starts_with("| `"))
        .filter_map(|line| line[1..].split_once('|'))
        .collect();
    for (name, callbacks) in &*INSIDE.lock().unwrap() {
        for callback in callbacks {
            assert!(
                rows.iter().any(|(functions, inside)| {
                    functions.contains(&format!("`{name}`"))
                        && inside.contains(&format!("`{callback}`"))
                }),
                "docs/plugin-guide.md: {callback} ran inside {name}, which the table lacks"
            );
        }
    }
}

/// 各节开头写着「还没接上」的函数。接好以后去掉那句话，这里就按表里写的核对。
/// Functions their section says are not wired up yet. Once that line is gone they are held to the
/// tables.
fn unfinished(docs: &str) -> BTreeSet<String> {
    let names = |text: &str| -> Vec<String> {
        let quoted = text.split('`').skip(1).step_by(2);
        quoted.map(str::to_owned).collect()
    };
    let mut unfinished = BTreeSet::new();
    for section in docs.split("\n## ") {
        let note = section.lines().find(|line| line.starts_with("> "));
        match note {
            Some(note) if note.contains("还没接上的：") => {
                unfinished.extend(names(note.split('，').next().unwrap()));
            }
            Some(note) if note.contains("实现还在接") => {
                let done = names(note.split("实现还在接").next().unwrap());
                let rows = section.lines().filter(|line| line.starts_with("| `"));
                let rows = rows.filter_map(|row| names(row).into_iter().next());
                unfinished.extend(rows.filter(|name| !done.contains(name)));
            }
            _ => {}
        }
    }
    unfinished
}

/// 速查表里每个函数写的错误码。 / The codes the reference lists for every function.
fn listed(docs: &str) -> BTreeMap<String, BTreeSet<String>> {
    let (_, tables) = docs.split_once("### 每个函数会返回哪些错误码").unwrap();
    let tables = tables.split("\n## ").next().unwrap();
    let mut listed = BTreeMap::new();
    for row in tables.lines().filter(|line| line.starts_with("| `")) {
        let mut cells = row.split('|').skip(1).map(|cell| {
            cell.split('`')
                .skip(1)
                .step_by(2)
                .map(str::to_owned)
                .collect::<BTreeSet<_>>()
        });
        let (names, codes) = (cells.next().unwrap(), cells.next().unwrap());
        for name in names {
            assert!(
                listed.insert(name.clone(), codes.clone()).is_none(),
                "{name} is listed twice"
            );
        }
    }
    listed
}
