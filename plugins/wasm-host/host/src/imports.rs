//! guest 的导入：逐个转到原生宿主的函数表，中间按 guest 隔离共享的原生身份。
//! Guest imports, each forwarded to the native host table within a separate native registration frame per component.
use crate::{
    clock, convert, host, limits,
    state::{Phase, State},
    wit,
};
use mc_bamboo_plugin_abi::{self as abi, Status};
use std::collections::HashMap;

type Done<T = ()> = Result<T, i32>;

const NO_CONTEXT: i32 = Status::NO_CONTEXT.0;
const INVALID: i32 = Status::INVALID.0;
const REFUSED: i32 = Status::REFUSED.0;
const TOO_OLD: i32 = Status::TOO_OLD.0;
const UNAVAILABLE: i32 = Status::UNAVAILABLE.0;

fn done(status: Status) -> Done {
    match status {
        Status::OK => Ok(()),
        Status(code) => Err(code),
    }
}

fn short(len: usize) -> Done {
    if len > limits::INPUT_BYTES {
        return Err(INVALID);
    }
    Ok(())
}

fn text(value: &str) -> Done<abi::Str> {
    short(value.len())?;
    Ok(abi::Str::borrowed(value))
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

fn uuid(u: wit::Uuid) -> abi::Uuid {
    abi::Uuid {
        high: u.high,
        low: u.low,
    }
}

fn target(t: wit::DataTarget) -> abi::DataTarget {
    abi::DataTarget {
        owner: t.owner,
        pos: pos(t.pos),
        kind: t.kind,
    }
}

fn item(i: abi::Item) -> wit::Item {
    wit::Item {
        id: i.id,
        count: i.count,
    }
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
        if status == Status::TOO_OLD && out.len > bytes.len() && out.len <= 16 << 20 {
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

/// 两段式读列表：先问个数，再按个数读。 / Read a list in two steps: count, then contents.
fn list<T: Default + Clone>(read: impl Fn(*mut T, u32, *mut u32) -> Status) -> Done<Vec<T>> {
    let mut count = 0;
    match read(std::ptr::null_mut(), 0, &mut count) {
        Status::OK => return Ok(Vec::new()),
        Status::TOO_OLD => {}
        status => return done(status).map(|()| Vec::new()),
    }
    let mut values = vec![T::default(); count as usize];
    done(read(values.as_mut_ptr(), count, &mut count))?;
    values.truncate(count as usize);
    Ok(values)
}

fn guest_keys(bytes: &[u8], guest: &str) -> Done<Vec<String>> {
    let keys: Vec<String> = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    let prefix = format!("wasm.{guest}:");
    Ok(keys
        .iter()
        .filter_map(|key| key.strip_prefix(&prefix).map(str::to_owned))
        .collect())
}

impl State {
    fn charge_query(&mut self) -> Done {
        self.queries_left = self.queries_left.checked_sub(1).ok_or(REFUSED)?;
        Ok(())
    }
    fn area_query(
        &mut self,
        bounds: wit::Area,
        limit: u32,
        read: abi::SnapshotBlocksFn,
    ) -> Done<Vec<u64>> {
        self.charge_query()?;
        let bounds = abi::Area {
            dimension: bounds.dimension,
            min: pos(bounds.min),
            max: pos(bounds.max),
        };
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
        if self.phase != Phase::Run || self.shared.disabled() {
            return Err(NO_CONTEXT);
        }
        host::table().ok_or(NO_CONTEXT)
    }

    /// 查表的接口在 `load` 里也能用。随数据包的表（`packs`）那时还没有；重放 `load` 时世界已经
    /// 有了，照样不给，每个实例才看到一样的结果。
    /// Table lookups also work in `load`. Tables from data packs (`packs`) do not exist yet; a
    /// replayed `load` runs in a world but is refused them too, so every instance sees the same.
    fn tables(&self, packs: bool) -> Done<&'static abi::HostTable> {
        match self.phase {
            Phase::Load | Phase::Replay if packs => Err(UNAVAILABLE),
            Phase::Load | Phase::Replay => host::table().ok_or(NO_CONTEXT),
            Phase::Manifest | Phase::Run => self.run(),
        }
    }

    /// 调一次原生宿主，把花在里面的时钟周期从 guest 的预算里扣掉。
    /// Call the native host once, keeping the ticks spent there out of the guest's budget.
    fn native<R>(&mut self, call: impl FnOnce() -> R) -> R {
        let before = clock::ticks();
        let result = call();
        self.meter.import_ticks += clock::ticks().saturating_sub(before);
        result
    }

    /// The native owner supplies the namespace. Accept the guest ID as a local shorthand.
    fn key(&self, key: &str) -> Done<String> {
        short(key.len())?;
        let id = &self.shared.id;
        let path = match key.split_once(':') {
            Some((namespace, path))
                if namespace == id || namespace.strip_prefix("wasm.") == Some(id.as_str()) =>
            {
                path
            }
            Some(_) => return Err(INVALID),
            None => key,
        };
        if path.is_empty() {
            return Err(INVALID);
        }
        Ok(path.to_owned())
    }

    fn task(&mut self, user: u64, schedule: impl FnOnce(abi::Task) -> Status) -> Done {
        let token = self
            .shared
            .tasks
            .lock()
            .insert(self.shared.index, user)
            .ok_or(REFUSED)?;
        let task = abi::Task {
            call: Some(host::task),
            retired: Some(host::retired),
            user: token,
        };
        let status = self.native(|| schedule(task));
        if status != Status::OK {
            self.shared.tasks.lock().take(token);
        }
        done(status)
    }
}

macro_rules! entry {
    ($table:expr, $name:ident) => {
        $table.$name.ok_or(TOO_OLD)?
    };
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
    fn register(&self, call: impl FnOnce() -> Done) -> Done {
        match self.phase {
            Phase::Load => call(),
            Phase::Replay => Ok(()),
            _ => Err(NO_CONTEXT),
        }
    }
}

include!("forward.rs");

impl wit::PluginImports for State {
    forward_imports!();

    fn register_channel(&mut self, channel: String) -> Done {
        short(channel.len())?;
        self.register(|| {
            host::declaration(
                &self.shared,
                host::table().and_then(|t| t.register_channel),
                &channel,
            )
        })
    }
    fn permission_node(&mut self, node: String, level: u8) -> Done {
        short(node.len())?;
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
            return Err(INVALID);
        }
        short(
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
        let reply = self.reply.ok_or(Status::UNAVAILABLE.0)?;
        let content = text(&content)?;
        done(self.native(|| unsafe { reply(content) }))
    }
    fn run_async(&mut self, user: u64) -> Done {
        let submit = entry!(self.run()?, run_async);
        self.task(user, |task| unsafe { submit(task) })
    }
    fn add_goal(&mut self, entity: u64, priority: u8, interval: u32, user: u64) -> Done {
        let f = entry!(self.run()?, add_goal);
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
            return Err(INVALID);
        }
        let title = text(&title)?;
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
    fn entities_in(&mut self, area: wit::Area, entity_type: i32) -> Done<Vec<wit::EntitySubject>> {
        let f = entry!(self.run()?, entities_in);
        self.charge_query()?;
        let bounds = abi::Area {
            dimension: area.dimension,
            min: pos(area.min),
            max: pos(area.max),
        };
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
        match self.phase {
            Phase::Load => host::listen(&self.shared, kind, priority, flags, user),
            Phase::Replay => Ok(()),
            _ => Err(NO_CONTEXT),
        }
    }

    fn command(&mut self, name: String, level: u8, user: u64) -> Done {
        match self.phase {
            Phase::Load => {
                short(name.len())?;
                host::command(&self.shared, &name, level, user)
            }
            Phase::Replay => Ok(()),
            _ => Err(NO_CONTEXT),
        }
    }

    fn command_tree(&mut self, scope: u8, nodes: Vec<wit::CommandTreeNode>) -> Done {
        match self.phase {
            Phase::Load => {
                short(nodes.iter().map(|node| node.name.len() + 64).sum())?;
                host::command_tree(&self.shared, scope, &nodes, None)
            }
            Phase::Replay => Ok(()),
            _ => Err(NO_CONTEXT),
        }
    }

    fn log(&mut self, level: u8, text: String) -> Done {
        if level > abi::LOG_TRACE {
            return Err(INVALID);
        }
        let table = host::table().ok_or(NO_CONTEXT)?;
        let Some(dropped) = self.shared.log_allowed() else {
            return Err(REFUSED);
        };
        let mut end = text.len().min(limits::LOG_LINE_BYTES);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let id = &self.shared.id;
        let line = if dropped > 0 {
            format!("[{id}] ({dropped} lines dropped) {}", &text[..end])
        } else {
            format!("[{id}] {}", &text[..end])
        };
        let log = entry!(table, log);
        done(self.native(|| unsafe { log(level, abi::Str::borrowed(&line)) }))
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
        let message = text(&message)?;
        done(self.native(|| unsafe { send(player, message, u8::from(json)) }))
    }

    fn title(&mut self, player: u64, title: String, subtitle: String) -> Done {
        let show = entry!(self.run()?, title);
        let (title, subtitle) = (text(&title)?, text(&subtitle)?);
        done(self.native(|| unsafe { show(player, title, subtitle) }))
    }

    fn action_bar(&mut self, player: u64, message: String) -> Done {
        let show = entry!(self.run()?, action_bar);
        let message = text(&message)?;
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
        Ok(item(out))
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
        let name = text(&name)?;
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
        let key = text(&key)?;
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
        let tag = text(&tag)?;
        let mut out = 0;
        done(self.native(|| unsafe { read(kind, id, tag, &mut out) }))?;
        Ok(out != 0)
    }
    fn parse_state(&mut self, input: String) -> Done<u64> {
        let read = entry!(self.tables(false)?, parse_state);
        let input = text(&input)?;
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
            return Err(INVALID);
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
        done(self.native(|| unsafe {
            write(
                target(to),
                edits.as_ptr(),
                edits.len() as u32,
                &mut conflict,
            )
        }))?;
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
        let bytes = self.native(|| buffer(|out| unsafe { read(target(of), out) }))?;
        guest_keys(&bytes, &self.shared.id)
    }
    fn has_permission(&mut self, player: u64, node: String) -> Done<bool> {
        let read = entry!(self.run()?, has_permission);
        let node = text(&node)?;
        self.charge_query()?;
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
        let shared = self.shared.clone();
        let mut tasks = shared.tasks.lock();
        let token = tasks.insert(shared.index, user).ok_or(REFUSED)?;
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
        if self.shared.tickets.lock().len() >= limits::CHUNK_TICKETS {
            return Err(REFUSED);
        }
        let mut ticket = 0;
        done(self.native(|| unsafe { acquire(dimension, chunk_x, chunk_z, &mut ticket) }))?;
        self.shared.tickets.lock().push(ticket);
        Ok(ticket)
    }

    fn release_chunk_ticket(&mut self, ticket: u64) -> Done {
        let release = entry!(self.run()?, release_chunk_ticket);
        // 只能交回自己取得的票。 / Only tickets this guest acquired can be released.
        if !self.shared.tickets.lock().contains(&ticket) {
            return Err(Status::NOT_FOUND.0);
        }
        done(self.native(|| unsafe { release(ticket) }))?;
        self.shared.tickets.lock().retain(|held| *held != ticket);
        Ok(())
    }

    fn island_value(&mut self, slot: u64) -> Done<String> {
        let read = entry!(self.run()?, island_value);
        let bytes = self.native(|| buffer(|out| unsafe { read(slot, out) }))?;
        String::from_utf8(bytes).map_err(|_| INVALID)
    }

    fn set_island_value(&mut self, slot: u64, value: String) -> Done {
        let write = entry!(self.run()?, set_island_value);
        let value = text(&value)?;
        done(self.native(|| unsafe { write(slot, value) }))
    }

    fn item_from_slot(&mut self, from: wit::DataTarget, slot: i32) -> Done<u64> {
        let copy = entry!(self.run()?, item_from_slot);
        let mut out = 0;
        done(self.native(|| unsafe { copy(target(from), slot, &mut out) }))?;
        Ok(out)
    }

    fn item_to_slot(&mut self, to: wit::DataTarget, slot: i32, item: u64) -> Done {
        let write = entry!(self.run()?, item_to_slot);
        done(self.native(|| unsafe { write(target(to), slot, item) }))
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
        Ok(item(out))
    }

    fn item_count(&mut self, stack: u64, count: i32) -> Done {
        let write = entry!(self.run()?, item_count);
        done(self.native(|| unsafe { write(stack, count) }))
    }

    fn item_component(&mut self, stack: u64, name: String) -> Done<Vec<u8>> {
        let read = entry!(self.run()?, item_component);
        let name = text(&name)?;
        self.native(|| buffer(|out| unsafe { read(stack, name, out) }))
    }

    fn set_item_component(&mut self, stack: u64, name: String, data: Vec<u8>) -> Done {
        let write = entry!(self.run()?, set_item_component);
        let name = text(&name)?;
        short(data.len())?;
        done(self.native(|| unsafe { write(stack, name, abi::Bytes::borrowed(&data)) }))
    }

    fn persistent_get(&mut self, of: wit::DataTarget, key: String, kind: u8) -> Done<Vec<u8>> {
        let read = entry!(self.run()?, persistent_get);
        let key = self.key(&key)?;
        self.native(|| {
            buffer(|out| unsafe { read(target(of), abi::Str::borrowed(&key), kind, out) })
        })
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
        short(data.len())?;
        done(self.native(|| unsafe {
            write(
                target(of),
                abi::Str::borrowed(&key),
                kind,
                abi::Bytes::borrowed(&data),
            )
        }))
    }

    fn persistent_remove(&mut self, of: wit::DataTarget, key: String) -> Done {
        let remove = entry!(self.run()?, persistent_remove);
        let key = self.key(&key)?;
        done(self.native(|| unsafe { remove(target(of), abi::Str::borrowed(&key)) }))
    }

    fn persistent_has(&mut self, of: wit::DataTarget, key: String) -> Done<bool> {
        let has = entry!(self.run()?, persistent_has);
        let key = self.key(&key)?;
        let mut out = 0;
        done(self.native(|| unsafe { has(target(of), abi::Str::borrowed(&key), &mut out) }))?;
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
        short(blocks.len().saturating_mul(12))?;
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
                _ => return Err(INVALID),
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
        Ok(items.into_iter().map(item).collect())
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
        short(items.len().saturating_mul(8))?;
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
        let out = self.suggest.ok_or(NO_CONTEXT)?;
        let value = text(&value)?;
        done(self.native(|| unsafe { (out.add)(out.output, value) }))
    }
}

#[cfg(test)]
mod key_tests {
    #[test]
    fn keys_are_relative_to_one_guest_only() {
        let keys = br#"["wasm.shop:a","wasm.shop:b","wasm.shop2:c","other:shop/d"]"#;
        assert_eq!(super::guest_keys(keys, "shop").unwrap(), ["a", "b"]);
        assert!(super::guest_keys(keys, "empty").unwrap().is_empty());
    }
}
