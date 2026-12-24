//! guest 的导入：逐个转到原生宿主的函数表，中间按 guest 隔离共享的原生身份。
//! Guest imports, each forwarded to the native host table within a separate native registration frame per component.
use crate::{
    clock, convert,
    exports::Entry,
    host, limits,
    state::{Phase, State, Warning},
    wit,
};
use mc_bamboo_plugin_abi::{self as abi, Status};
use std::collections::HashMap;

type Done<T = ()> = Result<T, i32>;

const NO_CONTEXT: i32 = Status::NO_CONTEXT.0;
const INVALID: i32 = Status::INVALID.0;
const REFUSED: i32 = Status::REFUSED.0;
const NOT_FOUND: i32 = Status::NOT_FOUND.0;
const TOO_OLD: i32 = Status::TOO_OLD.0;
const UNAVAILABLE: i32 = Status::UNAVAILABLE.0;

fn done(status: Status) -> Done {
    match status {
        Status::OK => Ok(()),
        Status(code) => Err(code),
    }
}

/// 空列表给空指针，「没写」和「写了零项」在原生接口里是一回事。
/// A null pointer for an empty list; the native interface treats none and zero entries alike.
fn list_ptr<T>(values: &[T]) -> *const T {
    if values.is_empty() {
        std::ptr::null()
    } else {
        values.as_ptr()
    }
}

/// 这张注册表来自数据包。 / This registry comes from data packs.
fn from_packs(kind: u8) -> bool {
    matches!(kind, abi::REGISTRY_DAMAGE_TYPE | abi::REGISTRY_BIOME)
}

fn pos(p: wit::BlockPos) -> abi::BlockPos {
    abi::BlockPos {
        x: p.x,
        y: p.y,
        z: p.z,
    }
}

fn location(l: wit::Location) -> abi::Location {
    abi::Location {
        dimension: l.dimension,
        x: l.x,
        y: l.y,
        z: l.z,
    }
}

fn area(a: wit::Area) -> abi::Area {
    abi::Area {
        dimension: a.dimension,
        min: pos(a.min),
        max: pos(a.max),
    }
}

fn uuid(u: wit::Uuid) -> abi::Uuid {
    abi::Uuid {
        high: u.high,
        low: u.low,
    }
}

/// 原生宿主说缓冲不够长：1.4 的函数返回 `TOO_SMALL`，更早的返回 `TOO_OLD`。
/// The native host found the buffer too short: `TOO_SMALL` since 1.4, `TOO_OLD` before.
fn too_short(status: Status) -> bool {
    status == Status::TOO_SMALL || status == Status::TOO_OLD
}

/// 向原生宿主要一段变长的字节：缓冲不够时按它报的长度重试。
/// Fetch variable-length bytes from the native host, retrying with the length it reports.
fn buffer(read: impl Fn(*mut abi::TextBuffer) -> Status) -> Done<Vec<u8>> {
    let mut bytes = vec![0; 256];
    loop {
        let mut out = abi::TextBuffer {
            ptr: bytes.as_mut_ptr(),
            capacity: bytes.len(),
            len: 0,
        };
        let status = read(&mut out);
        if too_short(status) && out.len > bytes.len() && out.len <= limits::LARGE_BYTES {
            bytes.resize(out.len, 0);
            continue;
        }
        done(status)?;
        if out.len > bytes.len() {
            return Err(INVALID);
        }
        bytes.truncate(out.len);
        return Ok(bytes);
    }
}

/// 两段式读列表：先问个数，再按个数读。名单会在两次之间变长，再试几次。
/// Read a list in two steps: count, then contents. A roster may grow in between, so try again.
fn list<T: Default + Clone>(read: impl Fn(*mut T, u32, *mut u32) -> Status) -> Done<Vec<T>> {
    let mut count = 0;
    let mut status = read(std::ptr::null_mut(), 0, &mut count);
    for _ in 0..4 {
        if status == Status::OK || !too_short(status) || count > ROWS {
            break;
        }
        let mut values = vec![T::default(); count as usize];
        let capacity = count;
        status = read(values.as_mut_ptr(), capacity, &mut count);
        if status == Status::OK {
            values.truncate(count as usize);
            return Ok(values);
        }
    }
    // 走到这里的 `OK` 是一项都没有。 / `OK` here means there was nothing to list.
    done(status).map(|()| Vec::new())
}

/// 一个列表最多多少项，只防宿主报错数。 / Longest list, only against a nonsensical count.
const ROWS: u32 = 1 << 20;

fn guest_keys(bytes: &[u8], guest: &str) -> Done<Vec<String>> {
    let keys: Vec<String> = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    let prefix = format!("wasm.{guest}:");
    Ok(keys
        .iter()
        .filter_map(|key| key.strip_prefix(&prefix).map(str::to_owned))
        .collect())
}

/// 还没执行的任务到了上限。 / The pending task limit was hit.
const TASKS: &str = "this component already has 4096 tasks waiting";

/// 一次宿主调用做成了没有。 / Whether a host call worked.
trait Outcome {
    fn failed(&self) -> bool;
}
impl Outcome for Status {
    fn failed(&self) -> bool {
        *self != Status::OK
    }
}
impl<T> Outcome for Done<T> {
    fn failed(&self) -> bool {
        self.is_err()
    }
}

macro_rules! entry {
    ($table:expr, $name:ident) => {
        $table.$name.ok_or(TOO_OLD)?
    };
}

impl State {
    /// 组件宿主自己拒绝了一次调用，没有问过原生宿主。原因留给 `last-error`。
    /// The component host turned a call down itself without asking the native one. The reason is
    /// kept for `last-error`.
    #[cold]
    fn refuse<T>(&self, code: i32, why: &str) -> Done<T> {
        self.said.set(Some(why.into()));
        Err(code)
    }
    fn short(&self, len: usize) -> Done {
        if len > limits::INPUT_BYTES {
            return self.refuse(INVALID, "an argument is over 1 MiB");
        }
        Ok(())
    }
    /// 一整个玩家、实体或结构文件的上限。 / The bound for whole players, entities and structure files.
    fn large(&self, len: usize) -> Done {
        if len > limits::LARGE_BYTES {
            return self.refuse(INVALID, "the data is over 16 MiB");
        }
        Ok(())
    }
    /// 交给原生宿主的列表。 / A list handed to the native host.
    fn rows<T>(&self, values: Vec<T>) -> Done<Vec<T>> {
        self.short(size_of_val(&values[..])).map(|()| values)
    }
    fn texts(&self, values: &[String]) -> Done<Vec<abi::Str>> {
        self.short(values.iter().map(|value| value.len() + 16).sum())?;
        Ok(values
            .iter()
            .map(|value| abi::Str::borrowed(value))
            .collect())
    }
    fn text(&self, value: &str) -> Done<abi::Str> {
        self.short(value.len())?;
        Ok(abi::Str::borrowed(value))
    }
    fn charge_query(&mut self) -> Done {
        let Some(left) = self.queries_left.checked_sub(1) else {
            return self.used_up(Warning::Queries, "queries", limits::QUERIES);
        };
        self.queries_left = left;
        Ok(())
    }
    fn charge_permission(&mut self) -> Done {
        let Some(left) = self.permissions_left.checked_sub(1) else {
            let limit = limits::PERMISSION_CHECKS;
            return self.used_up(Warning::Permissions, "permission checks", limit);
        };
        self.permissions_left = left;
        Ok(())
    }
    /// 和「被别的插件拒绝」是同一个返回码，所以在日志里说清楚。
    /// Shares its status with a refusal by another plugin, so the log says which it was.
    #[cold]
    fn used_up(&self, warning: Warning, what: &str, limit: u16) -> Done {
        if self.shared.due(warning) {
            let id = &self.shared.id;
            host::log(
                abi::LOG_WARN,
                &format!("guest {id}: more than {limit} {what} in one callback, refused"),
            );
        }
        self.refuse(
            REFUSED,
            &format!("more than {limit} {what} in one callback"),
        )
    }
    /// 回来时要叫组件的 `entry`；没有这个导出就先说清楚，免得一直等不到。
    /// A call that will come back through `entry`; without that export, say so now instead of
    /// never calling back.
    fn needs(&self, entry: Entry) -> Done {
        if self.shared.exports.has(entry) {
            return Ok(());
        }
        if self.shared.due(Warning::Export) {
            host::log(
                abi::LOG_WARN,
                &format!(
                    "guest {}: this call answers through `{}`, which the component does not \
                     export",
                    self.shared.id,
                    entry.name()
                ),
            );
        }
        let why = format!("the component does not export `{}`", entry.name());
        self.refuse(TOO_OLD, &why)
    }
    /// 写一行日志，带组件的名字，受每秒行数的限制。
    /// Write one log line with the component's name, subject to the rate limit.
    pub(crate) fn log_line(&mut self, level: u8, text: &str) -> Done {
        let table = host::table().ok_or(NO_CONTEXT)?;
        let Some(dropped) = self.shared.log_allowed() else {
            return self.refuse(REFUSED, "too many log lines within a second");
        };
        let text = &text[..text.floor_char_boundary(limits::LOG_LINE_BYTES)];
        let id = &self.shared.id;
        let line = if dropped > 0 {
            format!("[{id}] ({dropped} lines dropped) {text}")
        } else {
            format!("[{id}] {text}")
        };
        let log = table.log.ok_or(TOO_OLD)?;
        done(self.native(|| unsafe { log(level, abi::Str::borrowed(&line)) }))
    }
    /// 在组件自己的数据上做一件事。 / Work on the component's own data.
    ///
    /// 读在 `load` 里也行；写不行，`load` 每个实例都要跑一遍。
    /// Reading works in `load` too; writing does not, since every instance runs `load`.
    fn store<T>(
        &mut self,
        write: bool,
        work: impl FnOnce(&mut crate::kv::View<'_>) -> Result<T, i32>,
    ) -> Done<T> {
        let table = if write {
            self.run()?
        } else {
            self.tables(false)?
        };
        let directory = entry!(table, world_directory);
        let shared = self.shared.clone();
        let result = self.native(|| {
            shared.store.with(
                || match buffer(|out| unsafe { directory(out) }) {
                    Ok(path) => String::from_utf8(path)
                        .map(|path| Some(path.into()))
                        .map_err(|_| INVALID),
                    // 世界不存盘，数据也就只在内存里。 / An unsaved world keeps the data in memory only.
                    Err(UNAVAILABLE) => Ok(None),
                    Err(status) => Err(status),
                },
                work,
            )
        });
        result.or_else(|code| {
            let why = format!("the component's own data answered {}", Status(code));
            self.refuse(code, &why)
        })
    }
    /// 把存过的数据读进来。 / Read the saved data in.
    pub(crate) fn warm(&mut self) -> Done {
        self.store(false, |_| Ok(()))
    }
    fn area_query(
        &mut self,
        bounds: wit::Area,
        limit: u32,
        read: abi::SnapshotBlocksFn,
    ) -> Done<Vec<u64>> {
        self.charge_query()?;
        let bounds = area(bounds);
        // 结果不会比格子多，小选区就少占些。 / Never more results than cells, so small boxes take less.
        let side = |lo: i32, hi: i32| u64::try_from(i64::from(hi) - i64::from(lo)).unwrap_or(0);
        let cells = side(bounds.min.x, bounds.max.x)
            .saturating_mul(side(bounds.min.y, bounds.max.y))
            .saturating_mul(side(bounds.min.z, bounds.max.z));
        let room = cells.clamp(1, limit.into()) as u32;
        let mut out = vec![0; room as usize];
        let mut count = 0;
        done(self.native(|| unsafe { read(bounds, out.as_mut_ptr(), room, &mut count) }))?;
        if count > room {
            return Err(INVALID);
        }
        out.truncate(count as usize);
        Ok(out)
    }

    /// 只有运行阶段、guest 没被停用时才能调世界接口。
    /// World functions work only in the run phase of a guest that is not disabled.
    fn run(&self) -> Done<&'static abi::HostTable> {
        if self.phase != Phase::Run {
            let why = "`load` can only register and look names up; do this in `enable` or later";
            return self.refuse(NO_CONTEXT, why);
        }
        if self.shared.disabled() {
            return self.refuse(NO_CONTEXT, "this component was disabled");
        }
        host::table().ok_or(NO_CONTEXT)
    }

    /// 查表的接口在 `load` 里也能用。随数据包的表（`packs`）那时还没有；重放 `load` 时世界已经
    /// 有了，照样不给，每个实例才看到一样的结果。
    /// Table lookups also work in `load`. Tables from data packs (`packs`) do not exist yet; a
    /// replayed `load` runs in a world but is refused them too, so every instance sees the same.
    fn tables(&self, packs: bool) -> Done<&'static abi::HostTable> {
        match self.phase {
            Phase::Load | Phase::Replay if packs => {
                let why = "data packs are not loaded during `load`; look this up in `enable`";
                self.refuse(UNAVAILABLE, why)
            }
            Phase::Load | Phase::Replay => host::table().ok_or(NO_CONTEXT),
            Phase::Manifest | Phase::Run => self.run(),
        }
    }

    /// 调一次原生宿主，把花在里面的时间从 guest 的预算里扣掉。
    /// Call the native host once, keeping the time spent there out of the guest's budget.
    fn native<R: Outcome>(&mut self, call: impl FnOnce() -> R) -> R {
        let before = clock::nanos();
        let result = call();
        self.meter.import_nanos += clock::nanos().saturating_sub(before);
        if result.failed() {
            // 原生宿主自己记着原因，`last-error` 该问它了。 / The native host has the reason now.
            self.said.take();
        }
        result
    }

    /// The native owner supplies the namespace. Accept the guest ID as a local shorthand.
    fn key(&self, key: &str) -> Done<String> {
        self.short(key.len())?;
        let id = &self.shared.id;
        let path = match key.split_once(':') {
            Some((namespace, path))
                if namespace == id || namespace.strip_prefix("wasm.") == Some(id.as_str()) =>
            {
                path
            }
            Some(_) => return self.refuse(INVALID, "the key belongs to another plugin"),
            None => key,
        };
        if path.is_empty() {
            return self.refuse(INVALID, "the key is empty");
        }
        Ok(path.to_owned())
    }

    fn task(&mut self, user: u64, schedule: impl FnOnce(abi::Task) -> Status) -> Done {
        self.receipt(user, |user| {
            schedule(abi::Task {
                call: Some(host::task),
                retired: Some(host::retired),
                user,
            })
        })
    }

    /// 以后要么来 `on-task`、要么来 `on-retired` 的调用。`schedule` 收到交给原生宿主的数。
    /// A call later answered by either `on-task` or `on-retired`. `schedule` gets the number to
    /// hand to the native host.
    fn receipt(&mut self, user: u64, schedule: impl FnOnce(u64) -> Status) -> Done {
        self.needs(Entry::Task)?;
        self.token(user, schedule)
    }
    /// 记下组件的 `user`，把换来的令牌交给原生宿主。没排上就收回来。
    /// Note the component's `user` and hand the token for it to the native host, taking it back when
    /// that refuses.
    fn token(&mut self, user: u64, schedule: impl FnOnce(u64) -> Status) -> Done {
        let token = self.shared.tasks.lock().insert(self.shared.index, user);
        let Some(token) = token else {
            return self.refuse(REFUSED, TASKS);
        };
        let status = self.native(|| schedule(token));
        if status != Status::OK {
            self.shared.tasks.lock().take(token);
        }
        done(status)
    }
}

// ByteBuffer and TextBuffer have distinct ABI types, even though both carry bytes.
fn block_buffer(read: impl Fn(*mut abi::ByteBuffer) -> Status) -> Done<Vec<u8>> {
    buffer(|out| {
        let dst = unsafe { &mut *out };
        let mut b = abi::ByteBuffer {
            ptr: dst.ptr,
            capacity: dst.capacity,
            len: 0,
        };
        let code = read(&mut b);
        dst.len = b.len;
        code
    })
}

impl State {
    fn ticket_left(&self) -> Done {
        let tickets = self.shared.tickets.lock();
        if tickets.iter().filter(|(_, persist)| !persist).count() >= limits::CHUNK_TICKETS {
            return self.refuse(REFUSED, "this component already holds 256 chunk tickets");
        }
        Ok(())
    }
    fn register(&self, call: impl FnOnce() -> Done) -> Done {
        match self.phase {
            Phase::Load => {
                let result = call();
                if result.is_err() {
                    // 同 [`Self::native`]：更早的原因说的不是这一次。
                    // As in [`Self::native`]: an earlier reason is not about this call.
                    self.said.take();
                }
                result
            }
            Phase::Replay => Ok(()),
            _ => self.refuse(NO_CONTEXT, "this only works during `load`"),
        }
    }
    /// 离线存档也能当玩家传，句柄的高 32 位不是 0。记下用过它；不是这个组件打开的不许用，原生宿主
    /// 读写时不查是谁的。
    /// An offline save can stand for a player; its handle has high bits set. Note its use and refuse
    /// one this component did not open, as the native host does not ask whose it is.
    fn save(&self, player: u64) -> Done {
        if player >> 32 != 0 {
            self.open_save(player)?;
        }
        Ok(())
    }
    fn open_save(&self, save: u64) -> Done {
        if self.shared.saves.used(self.id, save) {
            return Ok(());
        }
        self.refuse(NOT_FOUND, "this component has no such save open")
    }
    fn target(&self, t: wit::DataTarget) -> Done<abi::DataTarget> {
        if t.kind == abi::DATA_PLAYER_FILE {
            self.open_save(t.owner)?;
        }
        Ok(abi::DataTarget {
            owner: t.owner,
            pos: pos(t.pos),
            kind: t.kind,
        })
    }
}

include!("forward.rs");

impl wit::bamboo::plugin::types::Host for State {}

impl wit::PluginImports for State {
    forward_imports!();

    fn kv_get(&mut self, key: String) -> Done<Option<Vec<u8>>> {
        self.store(false, |kv| kv.get(&key))
    }
    fn kv_set(&mut self, key: String, value: Vec<u8>, keep: bool) -> Done {
        self.store(true, |kv| kv.set(&key, &value, keep))
    }
    fn kv_remove(&mut self, key: String) -> Done<bool> {
        self.store(true, |kv| kv.remove(&key))
    }
    fn kv_add(&mut self, key: String, delta: i64, keep: bool) -> Done<i64> {
        self.store(true, |kv| kv.add(&key, delta, keep))
    }
    fn kv_swap(
        &mut self,
        key: String,
        old: Option<Vec<u8>>,
        new: Vec<u8>,
        keep: bool,
    ) -> Done<bool> {
        self.store(true, |kv| kv.swap(&key, old.as_deref(), &new, keep))
    }
    fn kv_list(&mut self, prefix: String, after: String, limit: u32) -> Done<Vec<wit::KvEntry>> {
        let rows = self.store(false, |kv| kv.list(&prefix, &after, limit))?;
        Ok(rows
            .into_iter()
            .map(|(key, value)| wit::KvEntry { key, value })
            .collect())
    }

    fn listen_in(&mut self, kind: u16, priority: u8, flags: u8, user: u64) -> Done {
        self.register(|| host::listen_in(&self.shared, kind, priority, flags, user))
    }
    fn on_islands_merged(&mut self, slot: u64, user: u64) -> Done {
        self.register(|| host::on_islands_merged(&self.shared, slot, user))
    }
    /// `load` 里和以后都能发布，和原生的一样。 / Works during `load` and later, as natively.
    fn provide_call(&mut self, name: String, version: u32, user: u64) -> Done {
        self.text(&name)?;
        match self.phase {
            Phase::Replay => Ok(()),
            Phase::Load => self.register(|| host::provide_call(&self.shared, &name, version, user)),
            _ => {
                self.run()?;
                let shared = self.shared.clone();
                self.native(|| host::provide_call(&shared, &name, version, user))
            }
        }
    }
    fn set_name_tag(&mut self, player: u64, tag: Option<wit::NameTag>) -> Done {
        let f = entry!(self.run()?, set_name_tag);
        let tag = match &tag {
            Some(tag) => Some(abi::NameTag {
                size: size_of::<abi::NameTag>() as u32,
                prefix: self.text(tag.prefix.as_deref().unwrap_or(""))?,
                suffix: self.text(tag.suffix.as_deref().unwrap_or(""))?,
                color: tag.color.map_or(-1, i32::from),
                visibility: tag.visibility.unwrap_or(abi::NAME_TAG_KEEP),
                collision: tag.collision.unwrap_or(abi::NAME_TAG_KEEP),
                see_invisible: tag.see_invisible.map_or(abi::NAME_TAG_KEEP, u8::from),
                ..Default::default()
            }),
            None => None,
        };
        let tag = tag.as_ref().map_or(std::ptr::null(), std::ptr::from_ref);
        done(self.native(|| unsafe { f(player, tag) }))
    }
    fn run_command(&mut self, as_player: u64, level: u8, line: String, user: Option<u64>) -> Done {
        let f = entry!(self.run()?, run_command);
        let line = self.text(&line)?;
        // 不要结果的不占任务名额。 / Without a wish for the result it takes no task.
        let Some(user) = user else {
            return done(self.native(|| unsafe { f(as_player, level, line, 0, None) }));
        };
        self.receipt(user, |user| unsafe {
            f(as_player, level, line, user, Some(host::task))
        })
    }
    fn permission_node_at(&mut self, index: u32) -> Done<wit::PermissionEntry> {
        let f = entry!(self.run()?, permission_node_at);
        let mut level = 0;
        let level_out = &raw mut level;
        let name = self.native(|| buffer(|out| unsafe { f(index, out, level_out) }))?;
        Ok(wit::PermissionEntry {
            name: String::from_utf8(name).map_err(|_| INVALID)?,
            level,
        })
    }
    fn override_command(&mut self, root: String) -> Done {
        self.short(root.len())?;
        self.register(|| {
            host::declaration(
                &self.shared,
                host::table().and_then(|t| t.override_command),
                &root,
            )
        })
    }
    /// 只看不取，和原生的一样。自己记着的总是更晚的那一次：原生宿主一失败，这边的就清掉了。
    /// Peeks, as natively. A reason kept here is always the later one, since a failure of the native
    /// host clears it.
    fn last_error(&mut self) -> Done<String> {
        if let Some(why) = self.said.take() {
            let text = format!("the component host refused: {why}");
            self.said.set(Some(why));
            return Ok(text);
        }
        let f = entry!(self.tables(false)?, last_error);
        let bytes = self.native(|| buffer(|out| unsafe { f(out) }))?;
        String::from_utf8(bytes).map_err(|_| INVALID)
    }
    fn read_chunk(&mut self, dim: u64, x: i32, z: i32, flags: u32, user: u64) -> Done {
        let f = entry!(self.run()?, read_chunk);
        self.needs(Entry::Chunk)?;
        self.token(user, |token| unsafe {
            f(dim, x, z, flags, Some(host::chunk), token)
        })
    }
    fn watch_blocks(&mut self, causes: u32) -> Done {
        self.register(|| {
            let f = entry!(host::table().ok_or(NO_CONTEXT)?, watch_blocks);
            done(unsafe { f(causes) })
        })
    }
    fn currency_top(
        &mut self,
        name: String,
        offset: u32,
        limit: u32,
    ) -> Done<Vec<wit::AccountRow>> {
        let f = entry!(self.run()?, currency_top);
        let name = self.text(&name)?;
        let mut rows = vec![abi::AccountRow::default(); limit.min(1024) as usize];
        let mut count = 0;
        done(self.native(|| unsafe {
            f(
                name,
                offset,
                rows.as_mut_ptr(),
                rows.len() as u32,
                &mut count,
            )
        }))?;
        rows.truncate(count as usize);
        Ok(rows
            .into_iter()
            .map(|row| wit::AccountRow {
                player: convert::uuid(row.player),
                balance: row.balance,
            })
            .collect())
    }
    fn count_items(&mut self, of: wit::DataTarget, sample: u64) -> Done<wit::ItemStock> {
        let f = entry!(self.run()?, count_items);
        let (mut count, mut room) = (0, 0);
        let of = self.target(of)?;
        done(self.native(|| unsafe { f(of, sample, &mut count, &mut room) }))?;
        Ok(wit::ItemStock { count, room })
    }
    /// 一次抽完：先问个数再抽的话，`seed` 是 0 时两次抽出来的不一样。
    /// Rolled in one go: asking for the count first would roll twice, differently when `seed` is 0.
    fn roll_loot(
        &mut self,
        table: String,
        at: wit::Location,
        killer: u64,
        tool: u64,
        seed: u64,
    ) -> Done<Vec<u64>> {
        let f = entry!(self.run()?, roll_loot);
        self.charge_query()?;
        let table = self.text(&table)?;
        let mut items = vec![0; 1024];
        let mut count = 0;
        done(self.native(|| unsafe {
            f(
                table,
                location(at),
                killer,
                tool,
                seed,
                items.as_mut_ptr(),
                items.len() as u32,
                &mut count,
            )
        }))?;
        items.truncate(count as usize);
        Ok(items)
    }
    fn open_window(&mut self, player: u64, spec: wit::WindowSpec) -> Done<i32> {
        let f = entry!(self.run()?, open_window);
        let slots: Vec<_> = self
            .rows(spec.slots)?
            .into_iter()
            .map(|slot| abi::WindowSlot {
                item: slot.item,
                rule: slot.rule,
                ..Default::default()
            })
            .collect();
        let native = abi::WindowSpec {
            size: size_of::<abi::WindowSpec>() as u32,
            title: self.text(&spec.title)?,
            kind: spec.kind,
            flags: spec.flags,
            count: slots.len() as u32,
            slots: list_ptr(&slots),
            user: spec.user,
            ..Default::default()
        };
        let mut out = 0;
        done(self.native(|| unsafe { f(player, &native, &mut out) }))?;
        Ok(out)
    }
    fn write_area(&mut self, bounds: wit::Area, states: Vec<Option<u64>>, edit: u32) -> Done<u32> {
        let f = entry!(self.run()?, write_area);
        self.charge_query()?;
        let states: Vec<_> = self
            .rows(states)?
            .into_iter()
            .map(|state| state.unwrap_or(abi::BLOCK_UNCHANGED))
            .collect();
        let mut out = 0;
        done(self.native(|| unsafe {
            f(
                area(bounds),
                list_ptr(&states),
                states.len() as u32,
                edit,
                &mut out,
            )
        }))?;
        Ok(out)
    }
    fn place_structure(&mut self, structure: u64, spec: wit::PlaceSpec, user: u64) -> Done {
        let f = entry!(self.run()?, place_structure);
        self.charge_query()?;
        self.shared.structures.used(self.id, structure);
        let native = abi::PlaceSpec {
            size: size_of::<abi::PlaceSpec>() as u32,
            dimension: spec.dimension,
            at: pos(spec.at),
            rotation: spec.rotation,
            mirror: spec.mirror,
            edit: spec.edit,
            flags: spec.flags,
            clip_min: pos(spec.clip_min),
            clip_max: pos(spec.clip_max),
            ..Default::default()
        };
        // 当场写完的没有回调，不占任务名额。 / Placing at once calls nothing back and takes no task.
        if spec.flags & abi::PLACE_NOW != 0 {
            return done(self.native(|| unsafe { f(structure, &native, user, None, None) }));
        }
        self.receipt(user, |user| unsafe {
            f(
                structure,
                &native,
                user,
                Some(host::task),
                Some(host::retired),
            )
        })
    }
    fn when_loaded(
        &mut self,
        dim: u64,
        x: i32,
        z: i32,
        radius: i32,
        timeout: u32,
        hold: bool,
        user: u64,
    ) -> Done<u64> {
        let f = entry!(self.run()?, when_loaded);
        if hold {
            self.ticket_left()?;
        }
        let mut ticket = 0;
        let out = if hold {
            &raw mut ticket
        } else {
            std::ptr::null_mut()
        };
        self.receipt(user, |user| unsafe {
            f(
                dim,
                x,
                z,
                radius,
                timeout,
                out,
                user,
                Some(host::task),
                Some(host::retired),
            )
        })?;
        if hold {
            self.shared.tickets.lock().push((ticket, false));
        }
        Ok(ticket)
    }
    fn acquire_chunk_ticket_at(
        &mut self,
        dim: u64,
        x: i32,
        z: i32,
        radius: i32,
        level: u8,
        persist: bool,
    ) -> Done<u64> {
        let f = entry!(self.run()?, acquire_chunk_ticket_at);
        if !persist {
            self.ticket_left()?;
        }
        let mut ticket = 0;
        done(
            self.native(|| unsafe { f(dim, x, z, radius, level, u8::from(persist), &mut ticket) }),
        )?;
        self.shared.tickets.lock().push((ticket, persist));
        Ok(ticket)
    }

    fn register_channel(&mut self, channel: String) -> Done {
        self.short(channel.len())?;
        self.register(|| {
            host::declaration(
                &self.shared,
                host::table().and_then(|t| t.register_channel),
                &channel,
            )
        })
    }
    fn permission_node(&mut self, node: String, level: u8) -> Done {
        self.short(node.len())?;
        self.register(|| host::permission_node(&self.shared, &node, level))
    }
    fn permission_provider(&mut self, user: u64) -> Done {
        self.register(|| host::permission_provider(&self.shared, user))
    }
    fn permission_tree(
        &mut self,
        scope: u8,
        nodes: Vec<wit::CommandTreeNode>,
        names: Vec<String>,
    ) -> Done {
        if nodes.len() != names.len() {
            return self.refuse(INVALID, "there must be one permission per node");
        }
        self.short(
            nodes
                .iter()
                .zip(&names)
                .map(|(node, s)| node.name.len() + s.len() + 64)
                .sum(),
        )?;
        self.register(|| host::command_tree(&self.shared, scope, &nodes, Some(&names)))
    }
    fn network_reply(&mut self, content: String) -> Done {
        self.run()?;
        let Some(reply) = self.reply else {
            return self.refuse(Status::UNAVAILABLE.0, "this event takes no reply");
        };
        let content = self.text(&content)?;
        done(self.native(|| unsafe { reply(content) }))
    }
    fn run_async(&mut self, user: u64) -> Done {
        let submit = entry!(self.run()?, run_async);
        self.task(user, |task| unsafe { submit(task) })
    }
    fn add_goal(&mut self, entity: u64, priority: u8, interval: u32, user: u64) -> Done {
        let f = entry!(self.run()?, add_goal);
        self.needs(Entry::Task)?;
        let task = abi::Task {
            call: Some(host::goal),
            retired: None,
            user,
        };
        done(self.native(|| unsafe { f(entity, priority, interval, task) }))
    }
    fn open_chest(&mut self, player: u64, title: String, slots: Vec<u64>, user: u64) -> Done<i32> {
        let f = entry!(self.run()?, open_chest);
        if slots.len() > 54 {
            return self.refuse(INVALID, "a chest has at most 54 slots");
        }
        let title = self.text(&title)?;
        let mut out = 0;
        done(self.native(|| unsafe {
            f(
                player,
                title,
                slots.as_ptr(),
                slots.len() as u32,
                user,
                &mut out,
            )
        }))?;
        Ok(out)
    }
    fn entities_in(
        &mut self,
        bounds: wit::Area,
        entity_type: i32,
    ) -> Done<Vec<wit::EntitySubject>> {
        let f = entry!(self.run()?, entities_in);
        self.charge_query()?;
        let bounds = area(bounds);
        let mut rows = vec![abi::EntitySubject::default(); 256];
        let mut count = 0;
        done(
            self.native(|| unsafe { f(bounds, entity_type, rows.as_mut_ptr(), 256, &mut count) }),
        )?;
        if count > 256 {
            return Err(INVALID);
        }
        Ok(rows
            .into_iter()
            .take(count as usize)
            .map(convert::subject)
            .collect())
    }

    fn listen(&mut self, kind: u16, priority: u8, flags: u8, user: u64) -> Done {
        self.register(|| host::listen(&self.shared, kind, priority, flags, user))
    }

    fn command(&mut self, name: String, level: u8, user: u64) -> Done {
        self.short(name.len())?;
        self.register(|| host::command(&self.shared, &name, level, user))
    }

    fn command_tree(&mut self, scope: u8, nodes: Vec<wit::CommandTreeNode>) -> Done {
        self.short(nodes.iter().map(|node| node.name.len() + 64).sum())?;
        self.register(|| host::command_tree(&self.shared, scope, &nodes, None))
    }

    fn log(&mut self, level: u8, text: String) -> Done {
        if level > abi::LOG_TRACE {
            return self.refuse(INVALID, "there is no such log level");
        }
        self.log_line(level, &text)
    }

    fn player_info(&mut self, player: u64) -> Done<wit::PlayerDetails> {
        let read = entry!(self.run()?, player_info);
        let mut out = abi::PlayerInfo::default();
        done(self.native(|| unsafe { read(player, &mut out) }))?;
        Ok(wit::PlayerDetails {
            uuid: wit::Uuid {
                high: out.uuid.high,
                low: out.uuid.low,
            },
            dimension: out.dimension,
            x: out.x,
            y: out.y,
            z: out.z,
            game_mode: out.game_mode,
        })
    }

    fn player_name(&mut self, player: u64) -> Done<String> {
        let read = entry!(self.run()?, player_name);
        let bytes = self.native(|| buffer(|out| unsafe { read(player, out) }))?;
        String::from_utf8(bytes).map_err(|_| INVALID)
    }

    fn message(&mut self, player: u64, message: String, json: bool) -> Done {
        let send = entry!(self.run()?, message);
        let message = self.text(&message)?;
        done(self.native(|| unsafe { send(player, message, u8::from(json)) }))
    }

    fn title(&mut self, player: u64, title: String, subtitle: String) -> Done {
        let show = entry!(self.run()?, title);
        let (title, subtitle) = (self.text(&title)?, self.text(&subtitle)?);
        done(self.native(|| unsafe { show(player, title, subtitle) }))
    }

    fn action_bar(&mut self, player: u64, message: String) -> Done {
        let show = entry!(self.run()?, action_bar);
        let message = self.text(&message)?;
        done(self.native(|| unsafe { show(player, message) }))
    }

    fn health(&mut self, player: u64) -> Done<f32> {
        let read = entry!(self.run()?, health);
        let mut out = 0.0;
        done(self.native(|| unsafe { read(player, &mut out) }))?;
        Ok(out)
    }

    fn inventory_slot(&mut self, player: u64, slot: i32) -> Done<wit::Item> {
        let read = entry!(self.run()?, inventory_slot);
        let mut out = abi::Item::default();
        done(self.native(|| unsafe { read(player, slot, &mut out) }))?;
        Ok(convert::item(out))
    }

    fn set_inventory_slot(&mut self, player: u64, slot: i32, value: wit::Item) -> Done {
        let write = entry!(self.run()?, set_inventory_slot);
        let value = abi::Item {
            id: value.id,
            count: value.count,
        };
        done(self.native(|| unsafe { write(player, slot, value) }))
    }

    fn read_block(&mut self, dimension: u64, at: wit::BlockPos) -> Done<u64> {
        let read = entry!(self.run()?, read_block);
        let mut out = 0;
        done(self.native(|| unsafe { read(dimension, pos(at), &mut out) }))?;
        Ok(out)
    }

    fn write_block(&mut self, dimension: u64, at: wit::BlockPos, state: u64) -> Done {
        let write = entry!(self.run()?, write_block);
        done(self.native(|| unsafe { write(dimension, pos(at), state) }))
    }

    fn find_block(&mut self, name: String) -> Done<u64> {
        let find = entry!(self.tables(false)?, find_block);
        let name = self.text(&name)?;
        let mut out = 0;
        done(self.native(|| unsafe { find(name, &mut out) }))?;
        Ok(out)
    }

    fn block_name(&mut self, state: u64) -> Done<String> {
        let read = entry!(self.tables(false)?, block_name);
        let bytes = self.native(|| buffer(|out| unsafe { read(state, out) }))?;
        String::from_utf8(bytes).map_err(|_| INVALID)
    }

    fn context_kind(&mut self) -> Done<u8> {
        let read = entry!(self.run()?, context_kind);
        let mut out = 0;
        done(self.native(|| unsafe { read(&mut out) }))?;
        Ok(out)
    }
    fn owns_chunk(&mut self, dim: u64, x: i32, z: i32) -> Done<bool> {
        let read = entry!(self.run()?, owns_chunk);
        let mut out = 0;
        done(self.native(|| unsafe { read(dim, x, z, &mut out) }))?;
        Ok(out != 0)
    }
    fn players_in(&mut self, bounds: wit::Area) -> Done<Vec<u64>> {
        let read = entry!(self.run()?, players_in);
        self.area_query(bounds, 256, read)
    }
    fn snapshot_blocks(&mut self, bounds: wit::Area) -> Done<Vec<Option<u64>>> {
        let read = entry!(self.run()?, snapshot_blocks);
        let values = self.area_query(bounds, 32_768, read)?;
        Ok(values
            .into_iter()
            .map(|v| (v != u64::MAX).then_some(v))
            .collect())
    }
    fn registry_id(&mut self, kind: u8, key: String) -> Done<i32> {
        let read = entry!(self.tables(from_packs(kind))?, registry_id);
        let key = self.text(&key)?;
        let mut out = 0;
        done(self.native(|| unsafe { read(kind, key, &mut out) }))?;
        Ok(out)
    }
    fn registry_key(&mut self, kind: u8, id: i32) -> Done<String> {
        let read = entry!(self.tables(from_packs(kind))?, registry_key);
        let bytes = self.native(|| buffer(|out| unsafe { read(kind, id, out) }))?;
        String::from_utf8(bytes).map_err(|_| INVALID)
    }
    fn in_tag(&mut self, kind: u8, id: i32, tag: String) -> Done<bool> {
        let read = entry!(self.tables(true)?, in_tag);
        let tag = self.text(&tag)?;
        let mut out = 0;
        done(self.native(|| unsafe { read(kind, id, tag, &mut out) }))?;
        Ok(out != 0)
    }
    fn parse_state(&mut self, input: String) -> Done<u64> {
        let read = entry!(self.tables(false)?, parse_state);
        let input = self.text(&input)?;
        let mut out = 0;
        done(self.native(|| unsafe { read(input, &mut out) }))?;
        Ok(out)
    }
    fn format_state(&mut self, state: u64) -> Done<String> {
        let read = entry!(self.tables(false)?, format_state);
        let bytes = self.native(|| buffer(|out| unsafe { read(state, out) }))?;
        String::from_utf8(bytes).map_err(|_| INVALID)
    }
    fn item_matches(&mut self, a: u64, b: u64, ignore_count: bool) -> Done<bool> {
        let read = entry!(self.run()?, item_matches);
        let mut out = 0;
        done(self.native(|| unsafe { read(a, b, ignore_count.into(), &mut out) }))?;
        Ok(out != 0)
    }
    fn commit_slots(
        &mut self,
        to: wit::DataTarget,
        edits: Vec<wit::SlotEdit>,
    ) -> Done<Option<i32>> {
        let write = entry!(self.run()?, commit_slots);
        if !(1..=41).contains(&edits.len()) {
            return self.refuse(INVALID, "between 1 and 41 slots can be edited at once");
        }
        let edits: Vec<_> = edits
            .into_iter()
            .map(|e| abi::SlotEdit {
                slot: e.slot,
                expected: e.expected,
                replacement: e.replacement,
            })
            .collect();
        let mut conflict = 0;
        let to = self.target(to)?;
        done(
            self.native(|| unsafe { write(to, edits.as_ptr(), edits.len() as u32, &mut conflict) }),
        )?;
        Ok((conflict >= 0).then_some(conflict))
    }
    fn food(&mut self, player: u64) -> Done<wit::FoodView> {
        let read = entry!(self.run()?, food);
        let mut out = abi::Food::default();
        done(self.native(|| unsafe { read(player, &mut out) }))?;
        Ok(wit::FoodView {
            level: out.level,
            saturation: out.saturation,
        })
    }
    fn experience(&mut self, player: u64) -> Done<wit::XpView> {
        let read = entry!(self.run()?, experience);
        let mut out = abi::Experience::default();
        done(self.native(|| unsafe { read(player, &mut out) }))?;
        Ok(wit::XpView {
            level: out.level,
            total: out.total,
            progress: out.progress,
        })
    }
    fn entity_by_uuid(&mut self, id: wit::Uuid) -> Done<u64> {
        let read = entry!(self.run()?, entity_by_uuid);
        let mut out = 0;
        done(self.native(|| unsafe { read(uuid(id), &mut out) }))?;
        Ok(out)
    }
    fn entity_subject_of(&mut self, entity: u64) -> Done<wit::EntitySubject> {
        let read = entry!(self.run()?, entity_subject);
        let mut out = abi::EntitySubject::default();
        done(self.native(|| unsafe { read(entity, &mut out) }))?;
        Ok(crate::convert::subject(out))
    }
    fn biome(&mut self, dim: u64, at: wit::BlockPos) -> Done<u32> {
        let read = entry!(self.run()?, biome);
        let mut out = 0;
        done(self.native(|| unsafe { read(dim, pos(at), &mut out) }))?;
        Ok(out)
    }
    fn heightmap(&mut self, dim: u64, x: i32, z: i32, kind: u8) -> Done<i32> {
        let read = entry!(self.run()?, heightmap);
        let mut out = 0;
        done(self.native(|| unsafe { read(dim, x, z, kind, &mut out) }))?;
        Ok(out)
    }
    fn persistent_keys(&mut self, of: wit::DataTarget) -> Done<Vec<String>> {
        let read = entry!(self.run()?, persistent_keys);
        let of = self.target(of)?;
        let bytes = self.native(|| buffer(|out| unsafe { read(of, out) }))?;
        guest_keys(&bytes, &self.shared.id)
    }
    fn has_permission(&mut self, player: u64, node: String) -> Done<bool> {
        let read = entry!(self.run()?, has_permission);
        let node = self.text(&node)?;
        self.charge_permission()?;
        let mut out = 0;
        done(self.native(|| unsafe { read(player, node, &mut out) }))?;
        Ok(out != 0)
    }
    fn game_tick(&mut self) -> Done<i64> {
        let read = entry!(self.run()?, game_tick);
        let mut out = 0;
        done(self.native(|| unsafe { read(&mut out) }))?;
        Ok(out)
    }

    fn schedule(&mut self, plan: wit::TaskPlan, user: u64) -> Done<u64> {
        let schedule = entry!(self.run()?, schedule);
        self.needs(Entry::Task)?;
        let shared = self.shared.clone();
        let mut tasks = shared.tasks.lock();
        let Some(token) = tasks.insert(shared.index, user) else {
            return self.refuse(REFUSED, TASKS);
        };
        let task = abi::Task {
            call: Some(host::task),
            retired: Some(host::retired),
            user: token,
        };
        let native = abi::TaskPlan {
            kind: plan.kind,
            delay: plan.delay,
            period: plan.period,
            dimension: plan.dimension,
            chunk_x: plan.chunk_x,
            chunk_z: plan.chunk_z,
            uuid: uuid(plan.id),
        };
        let mut id = 0;
        let status = self.native(|| unsafe { schedule(native, task, &mut id) });
        if status != Status::OK {
            tasks.take(token);
            return Err(status.0);
        }
        tasks.bind(token, id, plan.period != 0);
        Ok(token)
    }

    fn cancel_task(&mut self, token: u64) -> Done<bool> {
        let cancel = entry!(self.run()?, cancel_task);
        let shared = self.shared.clone();
        let mut tasks = shared.tasks.lock();
        let Some(id) = tasks.timer(token) else {
            return Ok(false);
        };
        let mut cancelled = 0;
        done(self.native(|| unsafe { cancel(id, &mut cancelled) }))?;
        if cancelled != 0 {
            tasks.take(token);
        }
        Ok(cancelled != 0)
    }

    fn run_global(&mut self, delay: u32, user: u64) -> Done {
        let run = entry!(self.run()?, run_global);
        self.task(user, |task| unsafe { run(delay, task) })
    }

    fn run_at(
        &mut self,
        dimension: u64,
        chunk_x: i32,
        chunk_z: i32,
        delay: u32,
        user: u64,
    ) -> Done {
        let run = entry!(self.run()?, run_at);
        self.task(user, |task| unsafe {
            run(dimension, chunk_x, chunk_z, delay, task)
        })
    }

    fn run_on_player(&mut self, id: wit::Uuid, delay: u32, user: u64) -> Done {
        let run = entry!(self.run()?, run_on_player);
        self.task(user, |task| unsafe { run(uuid(id), delay, task) })
    }

    fn run_on_entity(&mut self, id: wit::Uuid, delay: u32, user: u64) -> Done {
        let run = entry!(self.run()?, run_on_entity);
        self.task(user, |task| unsafe { run(uuid(id), delay, task) })
    }

    fn run_exclusive(&mut self, delay: u32, user: u64) -> Done {
        let run = entry!(self.run()?, run_exclusive);
        self.task(user, |task| unsafe { run(delay, task) })
    }

    fn request_teleport(
        &mut self,
        player: u64,
        to: wit::Location,
        yaw: f32,
        pitch: f32,
        user: u64,
    ) -> Done {
        let request = entry!(self.run()?, request_teleport);
        self.task(user, |task| unsafe {
            request(player, location(to), yaw, pitch, task)
        })
    }

    fn world_stats(&mut self) -> Done<wit::WorldCounts> {
        let read = entry!(self.run()?, world_stats);
        let mut out = abi::WorldStats::default();
        done(self.native(|| unsafe { read(&mut out) }))?;
        Ok(wit::WorldCounts {
            players: out.players,
            entities: out.entities,
            chunks: out.chunks,
        })
    }

    fn acquire_chunk_ticket(&mut self, dimension: u64, chunk_x: i32, chunk_z: i32) -> Done<u64> {
        let acquire = entry!(self.run()?, acquire_chunk_ticket);
        self.ticket_left()?;
        let mut ticket = 0;
        done(self.native(|| unsafe { acquire(dimension, chunk_x, chunk_z, &mut ticket) }))?;
        self.shared.tickets.lock().push((ticket, false));
        Ok(ticket)
    }

    fn release_chunk_ticket(&mut self, ticket: u64) -> Done {
        let release = entry!(self.run()?, release_chunk_ticket);
        // 重启前留下的票没有记，问原生宿主；别的插件的和交回过的都是「没有」。
        // Tickets kept over a restart are not recorded, so ask the native host. One of another
        // plugin and one already released are both "not found".
        let known = self
            .shared
            .tickets
            .lock()
            .iter()
            .any(|&(id, _)| id == ticket);
        if !known
            && !self
                .chunk_tickets()
                .is_ok_and(|own| own.iter().any(|own| own.ticket == ticket))
        {
            return self.refuse(NOT_FOUND, "this component holds no such chunk ticket");
        }
        done(self.native(|| unsafe { release(ticket) }))?;
        // 没放成的还占着名额。 / One that could not be released still counts.
        self.shared.tickets.lock().retain(|&(id, _)| id != ticket);
        Ok(())
    }

    fn island_value(&mut self, slot: u64) -> Done<String> {
        let read = entry!(self.run()?, island_value);
        let bytes = self.native(|| buffer(|out| unsafe { read(slot, out) }))?;
        String::from_utf8(bytes).map_err(|_| INVALID)
    }

    fn set_island_value(&mut self, slot: u64, value: String) -> Done {
        let write = entry!(self.run()?, set_island_value);
        let value = self.text(&value)?;
        done(self.native(|| unsafe { write(slot, value) }))
    }

    fn item_from_slot(&mut self, from: wit::DataTarget, slot: i32) -> Done<u64> {
        let copy = entry!(self.run()?, item_from_slot);
        let mut out = 0;
        let from = self.target(from)?;
        done(self.native(|| unsafe { copy(from, slot, &mut out) }))?;
        Ok(out)
    }

    fn item_to_slot(&mut self, to: wit::DataTarget, slot: i32, item: u64) -> Done {
        let write = entry!(self.run()?, item_to_slot);
        let to = self.target(to)?;
        done(self.native(|| unsafe { write(to, slot, item) }))
    }

    fn item_new(&mut self, value: wit::Item) -> Done<u64> {
        let create = entry!(self.run()?, item_new);
        let value = abi::Item {
            id: value.id,
            count: value.count,
        };
        let mut out = 0;
        done(self.native(|| unsafe { create(value, &mut out) }))?;
        Ok(out)
    }

    fn item_info(&mut self, stack: u64) -> Done<wit::Item> {
        let read = entry!(self.run()?, item_info);
        let mut out = abi::Item::default();
        done(self.native(|| unsafe { read(stack, &mut out) }))?;
        Ok(convert::item(out))
    }

    fn item_count(&mut self, stack: u64, count: i32) -> Done {
        let write = entry!(self.run()?, item_count);
        done(self.native(|| unsafe { write(stack, count) }))
    }

    fn item_component(&mut self, stack: u64, name: String) -> Done<Vec<u8>> {
        let read = entry!(self.run()?, item_component);
        let name = self.text(&name)?;
        self.native(|| buffer(|out| unsafe { read(stack, name, out) }))
    }

    fn set_item_component(&mut self, stack: u64, name: String, data: Vec<u8>) -> Done {
        let write = entry!(self.run()?, set_item_component);
        let name = self.text(&name)?;
        self.short(data.len())?;
        done(self.native(|| unsafe { write(stack, name, abi::Bytes::borrowed(&data)) }))
    }

    fn persistent_get(&mut self, of: wit::DataTarget, key: String, kind: u8) -> Done<Vec<u8>> {
        let read = entry!(self.run()?, persistent_get);
        let key = self.key(&key)?;
        let of = self.target(of)?;
        self.native(|| buffer(|out| unsafe { read(of, abi::Str::borrowed(&key), kind, out) }))
    }

    fn persistent_set(
        &mut self,
        of: wit::DataTarget,
        key: String,
        kind: u8,
        data: Vec<u8>,
    ) -> Done {
        let write = entry!(self.run()?, persistent_set);
        let key = self.key(&key)?;
        self.short(data.len())?;
        let of = self.target(of)?;
        done(self.native(|| unsafe {
            write(
                of,
                abi::Str::borrowed(&key),
                kind,
                abi::Bytes::borrowed(&data),
            )
        }))
    }

    fn persistent_remove(&mut self, of: wit::DataTarget, key: String) -> Done {
        let remove = entry!(self.run()?, persistent_remove);
        let key = self.key(&key)?;
        let of = self.target(of)?;
        done(self.native(|| unsafe { remove(of, abi::Str::borrowed(&key)) }))
    }

    fn persistent_has(&mut self, of: wit::DataTarget, key: String) -> Done<bool> {
        let has = entry!(self.run()?, persistent_has);
        let key = self.key(&key)?;
        let mut out = 0;
        let of = self.target(of)?;
        done(self.native(|| unsafe { has(of, abi::Str::borrowed(&key), &mut out) }))?;
        Ok(out != 0)
    }

    fn event_blocks(&mut self) -> Done<Vec<wit::BlockPos>> {
        let cells = match &self.edits.blocks {
            Some(cells) => cells.clone(),
            None => {
                let read = entry!(self.run()?, event_blocks);
                self.native(|| list(|out, capacity, count| unsafe { read(out, capacity, count) }))?
            }
        };
        Ok(cells
            .into_iter()
            .map(|p| wit::BlockPos {
                x: p.x,
                y: p.y,
                z: p.z,
            })
            .collect())
    }

    /// 收窄的结果先留在宿主这边：原生宿主不能把收窄撤回，所以等回调成功返回再交过去。
    /// The narrowed list stays here first: the native host cannot undo a narrowing, so it
    /// is handed over once the callback has succeeded.
    fn set_event_blocks(&mut self, blocks: Vec<wit::BlockPos>) -> Done {
        let read = entry!(self.run()?, event_blocks);
        self.short(blocks.len().saturating_mul(12))?;
        let current = match &self.edits.blocks {
            Some(cells) => cells.clone(),
            None => {
                self.native(|| list(|out, capacity, count| unsafe { read(out, capacity, count) }))?
            }
        };
        let mut free: HashMap<(i32, i32, i32), u32> = HashMap::with_capacity(current.len());
        for cell in &current {
            *free.entry((cell.x, cell.y, cell.z)).or_default() += 1;
        }
        let mut kept = Vec::with_capacity(blocks.len());
        for cell in blocks {
            match free.get_mut(&(cell.x, cell.y, cell.z)) {
                Some(left) if *left > 0 => *left -= 1,
                _ => {
                    let why = "the list may only keep cells of the event, each once";
                    return self.refuse(INVALID, why);
                }
            }
            kept.push(pos(cell));
        }
        self.edits.blocks = Some(kept);
        Ok(())
    }

    fn event_amount(&mut self) -> Done<i32> {
        let read = entry!(self.run()?, event_amount);
        let mut out = 0;
        done(self.native(|| unsafe { read(&mut out) }))?;
        Ok(out)
    }

    /// 立即写给原生宿主，让范围检查的结果马上返回；第一次写之前记下原值，回调失败时写回去。
    /// Written through at once so the range check answers immediately; the value before
    /// the first write is kept and written back if the callback fails.
    fn set_event_amount(&mut self, value: i32) -> Done {
        let table = self.run()?;
        let (read, write) = (entry!(table, event_amount), entry!(table, set_event_amount));
        let mut before = 0;
        if self.edits.amount.is_none() {
            done(self.native(|| unsafe { read(&mut before) }))?;
        }
        done(self.native(|| unsafe { write(value) }))?;
        self.edits.amount.get_or_insert(before);
        Ok(())
    }

    fn event_items(&mut self) -> Done<Vec<wit::Item>> {
        let read = entry!(self.run()?, event_items);
        let items =
            self.native(|| list(|out, capacity, count| unsafe { read(out, capacity, count) }))?;
        Ok(items.into_iter().map(convert::item).collect())
    }

    /// 同 [`Self::set_event_amount`]：立即写，失败时把原列表写回去。原生宿主按监听器开始时
    /// 的列表决定保留哪些组件，所以写回原列表能完整还原。
    ///
    /// Like [`Self::set_event_amount`]: written through and restored on failure. The native
    /// host keeps components relative to the list at listener entry, so writing the
    /// original list back restores it exactly.
    fn set_event_items(&mut self, items: Vec<wit::Item>) -> Done {
        let table = self.run()?;
        let (read, write) = (entry!(table, event_items), entry!(table, set_event_items));
        self.short(items.len().saturating_mul(8))?;
        let before =
            match self.edits.items {
                Some(_) => None,
                None => Some(self.native(|| {
                    list(|out, capacity, count| unsafe { read(out, capacity, count) })
                })?),
            };
        let next: Vec<abi::Item> = items
            .iter()
            .map(|item| abi::Item {
                id: item.id,
                count: item.count,
            })
            .collect();
        done(self.native(|| unsafe { write(next.as_ptr(), next.len() as u32) }))?;
        if let Some(before) = before {
            self.edits.items = Some(before);
        }
        Ok(())
    }

    fn add_suggestion(&mut self, value: String) -> Done {
        let Some(out) = self.suggest else {
            return self.refuse(NO_CONTEXT, "this only works while completing a command");
        };
        let value = self.text(&value)?;
        done(self.native(|| unsafe { (out.add)(out.output, value) }))
    }
}

#[cfg(test)]
mod key_tests {
    use super::{Done, Status, buffer, list};

    #[test]
    fn short_buffers_are_retried_whichever_way_the_host_says_so() {
        for code in [Status::TOO_OLD, Status::TOO_SMALL] {
            let bytes = buffer(|out| {
                let out = unsafe { &mut *out };
                out.len = 300;
                if out.capacity < 300 {
                    return code;
                }
                unsafe { out.ptr.write_bytes(7, 300) };
                Status::OK
            });
            assert_eq!(bytes, Ok(vec![7; 300]));
            // 第二次问的时候多了一项。 / One more entry by the second call.
            let asked = std::cell::Cell::new(0);
            let rows: Done<Vec<u32>> = list(|out: *mut u32, capacity, count| {
                asked.set(asked.get() + 1);
                let there = if asked.get() == 1 { 2 } else { 3 };
                unsafe { count.write(there) };
                if capacity < there {
                    return code;
                }
                unsafe { out.write_bytes(1, there as usize) };
                Status::OK
            });
            assert_eq!(rows, Ok(vec![0x0101_0101; 3]));
        }
        let none: Done<Vec<u32>> = list(|_, _, _| Status::OK);
        assert_eq!(none, Ok(Vec::new()));
        let refused: Done<Vec<u32>> = list(|_, _, _| Status::TOO_OLD);
        assert_eq!(refused, Err(6));
    }

    #[test]
    fn keys_are_relative_to_one_guest_only() {
        let keys = br#"["wasm.shop:a","wasm.shop:b","wasm.shop2:c","other:shop/d"]"#;
        assert_eq!(super::guest_keys(keys, "shop").unwrap(), ["a", "b"]);
        assert!(super::guest_keys(keys, "empty").unwrap().is_empty());
    }
}
