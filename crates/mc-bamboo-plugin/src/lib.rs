//! 插件的发现、装载和生命周期。 / Native plugin discovery and lifecycle.
mod channels;
mod command;
mod executor;
mod logging;
mod manifest;
mod network;
mod noop;
mod runtime;
pub use command::{Argument, ArgumentValue, CommandNode, CommandTree, SuggestionInput};
pub use noop::{
    air_veto_noop, attack_veto_noop, cancelling_noop, noop, parallel_noop, parity_from_env,
    spawn_veto_noop,
};
mod permissions;
pub use permissions::valid_permission_key;
pub use runtime::TicketChange;
pub use runtime::{Command, Context, Event, Lease, Scheduled, Target};

pub use mc_bamboo_plugin_abi as abi;
use std::{
    cell::RefCell,
    mem::ManuallyDrop,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
use tracing::error;

/// 编译目标决定包内动态库的位置。 / Build target selects the packaged library.
pub const TARGET: &str = env!("BAMBOO_PLUGIN_TARGET");

/// 冻结的监听登记，plugin 是装载序的下标。 / Frozen listener with its load-order index.
#[derive(Clone, Copy, Debug)]
pub struct Registration {
    /// 装载序号 / Plugin index.
    pub plugin: usize,
    /// 事件种类 / Event kind.
    pub kind: u16,
    /// 优先级 / Priority.
    pub priority: u8,
    /// 监听标志 / Listener flags.
    pub flags: u8,
    /// 指向常驻原生代码 / Resident native callback.
    pub call: abi::ListenerFn,
    /// 插件自己的值 / Opaque plugin cookie.
    pub user: u64,
}

/// 成功完成装载的插件。 / A plugin that completed load.
pub struct Plugin {
    pack_folder: std::path::PathBuf,
    extracted_pack: Option<Arc<tempfile::TempDir>>,
    id: String,
    disabled: AtomicBool,
    next_ticket: std::sync::atomic::AtomicU64,
    active: [AtomicUsize; runtime::CALLBACK_COUNT],
    logs: &'static logging::LogSites,
    enable: abi::LifecycleFn,
    disable: abi::LifecycleFn,
}

impl Plugin {
    /// 清单标识符。 / Manifest identifier.
    pub fn id(&self) -> &str {
        &self.id
    }
    /// 回调出错后对所有线程可见。 / Visible on every thread after callback failure.
    pub fn disabled(&self) -> bool {
        self.disabled.load(Ordering::Acquire)
    }

    /// 当前插件随附的数据包目录。 / Directory containing this plugin's bundled data pack.
    pub fn datapack(&self) -> &Path {
        self.extracted_pack
            .as_ref()
            .map_or(&self.pack_folder, |dir| dir.path())
    }

    fn result(&self, callback: &str, status: abi::Status) {
        if status != abi::Status::OK {
            self.disabled.store(true, Ordering::Release);
            error!(plugin = %self.id, callback, status = status.0, panicked = (status == abi::Status::PANICKED), "plugin callback failed");
        }
    }
}

struct Frame {
    channels: Vec<String>,
    plugin: Arc<Plugin>,
    index: usize,
    callback: &'static str,
    registrations: Option<Vec<Registration>>,
    commands: Vec<Command>,
    trees: Vec<CommandTree>,
    permissions: std::collections::BTreeMap<String, u8>,
    providing: Option<permissions::Provider>,
    provider_taken: bool,
}

thread_local! { static CURRENT: RefCell<Option<Frame>> = const { RefCell::new(None) }; }

/// 崩溃报告可读取本线程的插件和回调。 / Current plugin and callback for thread diagnostics.
pub fn current_callback() -> Option<(String, &'static str)> {
    runtime::current().or_else(|| {
        CURRENT.with_borrow(|frame| frame.as_ref().map(|f| (f.plugin.id.clone(), f.callback)))
    })
}

fn invoke(frame: Frame, call: impl FnOnce() -> abi::Status) -> (abi::Status, Frame) {
    runtime::assert_callback_thread();
    let previous = CURRENT.replace(Some(frame));
    let status = call();
    let completed = CURRENT
        .replace(previous)
        .expect("回调上下文 / active callback");
    completed.plugin.result(completed.callback, status);
    (status, completed)
}

unsafe extern "C" fn log(level: u8, text: abi::Str) -> abi::Status {
    let write = |plugin: &Plugin| {
        let Some(message) = (unsafe { text.as_str() }) else {
            return abi::Status::INVALID;
        };
        plugin.logs.write(level, message);
        abi::Status::OK
    };
    runtime::with_logger(write).unwrap_or_else(|| {
        CURRENT.with_borrow(|frame| {
            frame
                .as_ref()
                .map_or(abi::Status::NO_CONTEXT, |f| write(&f.plugin))
        })
    })
}
unsafe extern "C" fn register_command(
    name: abi::Str,
    level: u8,
    call: Option<abi::CommandFn>,
    user: u64,
) -> abi::Status {
    CURRENT.with_borrow_mut(|frame| {
        let Some(frame) = frame else {
            return abi::Status::NO_CONTEXT;
        };
        let (Some(name), Some(call)) = (unsafe { name.as_str() }, call) else {
            return abi::Status::INVALID;
        };
        if !manifest::valid_id(name)
            || level > 4
            || frame.commands.iter().any(|cmd| cmd.name == name)
            || frame.trees.iter().any(|tree| tree.nodes[0].name == name)
        {
            return abi::Status::INVALID;
        }
        frame.commands.push(Command {
            name: name.to_owned(),
            level,
            call,
            user,
            plugin: frame.index,
        });
        abi::Status::OK
    })
}

unsafe extern "C" fn listen(
    kind: u16,
    priority: u8,
    flags: u8,
    call: Option<abi::ListenerFn>,
    user: u64,
) -> abi::Status {
    CURRENT.with_borrow_mut(|frame| {
        let Some(frame) = frame else {
            return abi::Status::NO_CONTEXT;
        };
        let Some(pending) = &mut frame.registrations else {
            return abi::Status::NO_CONTEXT;
        };
        let Some(call) = call else {
            return abi::Status::INVALID;
        };
        if usize::from(kind) >= abi::EVENT_COUNT
            || priority > abi::MONITOR
            || flags & !abi::IGNORE_CANCELLED != 0
        {
            return abi::Status::INVALID;
        }
        pending.push(Registration {
            plugin: frame.index,
            kind,
            priority,
            flags,
            call,
            user,
        });
        abi::Status::OK
    })
}

static HOST: abi::HostTable = abi::HostTable {
    size: size_of::<abi::HostTable>() as u32,
    abi_minor: abi::ABI_MINOR,
    log: Some(log),
    listen: Some(listen),
    command: Some(register_command),
    player_info: Some(runtime::player_info),
    player_name: Some(runtime::player_name),
    message: Some(runtime::message),
    read_block: Some(runtime::read_block),
    write_block: Some(runtime::write_block),
    find_block: Some(runtime::find_block),
    block_name: Some(runtime::block_name),
    game_tick: Some(runtime::game_tick),
    register_channel: Some(channels::register),
    player_channel: Some(runtime::player_channel),
    send_payload: Some(runtime::send_payload),
    run_async: Some(runtime::run_async),
    run_global: Some(runtime::run_global),
    run_at: Some(runtime::run_at),
    run_on_player: Some(runtime::run_on_player),
    health: Some(runtime::health),
    set_health: Some(runtime::set_health),
    food: Some(runtime::food),
    set_food: Some(runtime::set_food),
    experience: Some(runtime::experience),
    set_experience: Some(runtime::set_experience),
    set_game_mode: Some(runtime::set_game_mode),
    effect: Some(runtime::effect),
    add_effect: Some(runtime::add_effect),
    remove_effect: Some(runtime::remove_effect),
    kick: Some(runtime::kick),
    title: Some(runtime::title),
    action_bar: Some(runtime::action_bar),
    sound: Some(runtime::sound),
    particles: Some(runtime::particles),
    request_teleport: Some(runtime::request_teleport),
    run_on_entity: Some(runtime::run_on_entity),
    entity_by_uuid: Some(runtime::entity_by_uuid),
    entity_by_id: Some(runtime::entity_by_id),
    entity_subject: Some(runtime::entity_subject),
    entity_velocity: Some(runtime::entity_velocity),
    set_entity_velocity: Some(runtime::set_entity_velocity),
    set_entity_position: Some(runtime::set_entity_position),
    set_entity_type: Some(runtime::set_entity_type),
    entity_health: Some(runtime::entity_health),
    set_entity_health: Some(runtime::set_entity_health),
    entity_name: Some(runtime::entity_name),
    set_entity_name: Some(runtime::set_entity_name),
    entity_tags: Some(runtime::entity_tags),
    set_entity_tag: Some(runtime::set_entity_tag),
    spawn_entity: Some(runtime::spawn_entity),
    remove_entity: Some(runtime::remove_entity),
    ride_entity: Some(runtime::ride_entity),
    island_random: Some(runtime::island_random),
    island_value: Some(runtime::island_value),
    set_island_value: Some(runtime::set_island_value),
    item_from_slot: Some(runtime::items::item_from_slot),
    item_to_slot: Some(runtime::items::item_to_slot),
    item_new: Some(runtime::items::item_new),
    item_info: Some(runtime::items::item_info),
    item_count: Some(runtime::items::item_count),
    item_encode: Some(runtime::items::item_encode),
    item_decode: Some(runtime::items::item_decode),
    item_component: Some(runtime::items::item_component),
    set_item_component: Some(runtime::items::set_item_component),
    persistent_get: Some(runtime::items::persistent_get),
    persistent_set: Some(runtime::items::persistent_set),
    persistent_remove: Some(runtime::items::persistent_remove),
    persistent_has: Some(runtime::items::persistent_has),
    persistent_keys: Some(runtime::items::persistent_keys),
    read_block_entity: Some(runtime::read_block_entity),
    write_block_entity: Some(runtime::write_block_entity),
    container_slot: Some(runtime::container_slot),
    set_container_slot: Some(runtime::set_container_slot),
    biome: Some(runtime::biome),
    heightmap: Some(runtime::heightmap),
    command_tree: Some(command::register_tree),
    run_exclusive: Some(runtime::run_exclusive),
    acquire_chunk_ticket: Some(runtime::acquire_chunk_ticket),
    release_chunk_ticket: Some(runtime::release_chunk_ticket),
    world_stats: Some(runtime::world_stats),
    inventory_slot: Some(runtime::inventory_slot),
    set_inventory_slot: Some(runtime::set_inventory_slot),
    chat_replace: Some(runtime::chat_replace),
    chat_decorate: Some(runtime::chat_decorate),
    scoreboard_read: Some(runtime::scoreboard_read),
    scoreboard_write: Some(runtime::scoreboard_write),
    tab_header_footer: Some(runtime::tab_header_footer),
    tab_display_name: Some(runtime::tab_display_name),
    boss_bar_read: Some(runtime::boss_bar_read),
    boss_bar_write: Some(runtime::boss_bar_write),
    chat_decorate_inline: Some(runtime::chat_decorate_inline),
    permission_node: Some(permissions::register_node),
    permission_provider: Some(permissions::register_provider),
    has_permission: Some(runtime::has_permission),
    permission_tree: Some(command::register_permission_tree),
};

/// 在世界打开前暂存登记，供动态装载和进程内测试共用。
/// Load-time builder shared by dynamic discovery and in-process tests.
#[derive(Default)]
pub struct Loader {
    channels: channels::Channels,
    plugins: Vec<Arc<Plugin>>,
    listeners: Vec<Registration>,
    commands: Vec<Command>,
    trees: Vec<CommandTree>,
    permissions: std::collections::BTreeMap<String, u8>,
    provider: Option<permissions::Provider>,
}

impl Loader {
    /// 使用同一个登记过程装载一个静态或动态描述符。
    /// Load one static or dynamic descriptor through the same registration path.
    ///
    /// # Safety
    /// 描述符正确对齐，前缀大小真实。插件函数遵守 ABI，代码在进程内永久有效。
    /// The descriptor must be aligned with a truthful size prefix. Callbacks must obey the
    /// contract and their code must stay resident for the life of the process.
    pub unsafe fn register(
        &mut self,
        id: &str,
        dir: &Path,
        ptr: *const abi::PluginDescriptor,
    ) -> Result<(), String> {
        unsafe { self.register_package(id, dir, ptr, None) }
    }

    unsafe fn register_package(
        &mut self,
        id: &str,
        dir: &Path,
        ptr: *const abi::PluginDescriptor,
        extracted_pack: Option<Arc<tempfile::TempDir>>,
    ) -> Result<(), String> {
        if !manifest::valid_id(id) || self.plugins.iter().any(|p| p.id == id) {
            return Err(format!("invalid or duplicate plugin id: {id}"));
        }
        let dir = std::path::absolute(dir).map_err(|e| e.to_string())?;
        let dir = dir.to_str().ok_or("plugin directory is not valid UTF-8")?;
        // 旧插件只分配 1.0 前缀，表尾追加后仍然只读已验证的字段。 / Older plugins allocate only the 1.0 prefix.
        const PREFIX: usize = std::mem::offset_of!(abi::PluginDescriptor, on_disable)
            + size_of::<Option<abi::LifecycleFn>>();
        if ptr.is_null() || unsafe { ptr.cast::<u32>().read() } < PREFIX as u32 {
            return Err("missing or truncated plugin descriptor".into());
        }
        let (major, minor) = unsafe { ((*ptr).abi_major, (*ptr).abi_minor) };
        if major != abi::ABI_MAJOR || !abi::supports_minor(abi::ABI_MINOR, minor) {
            return Err(format!(
                "plugin ABI {major}.{minor} does not match host {}.{}",
                abi::ABI_MAJOR,
                abi::ABI_MINOR
            ));
        }
        let load = unsafe { (*ptr).on_load }.ok_or("missing on_load")?;
        let enable = unsafe { (*ptr).on_enable }.ok_or("missing on_enable")?;
        let disable = unsafe { (*ptr).on_disable }.ok_or("missing on_disable")?;
        let plugin = Arc::new(Plugin {
            id: id.to_owned(),
            pack_folder: Path::new(dir).join("datapack"),
            extracted_pack,
            logs: logging::LogSites::for_id(id),
            disabled: AtomicBool::new(false),
            next_ticket: std::sync::atomic::AtomicU64::new(0),
            active: std::array::from_fn(|_| AtomicUsize::new(0)),
            enable,
            disable,
        });
        let info = abi::LoadInfo {
            size: size_of::<abi::LoadInfo>() as u32,
            plugin_dir: abi::Str::borrowed(dir),
        };
        let frame = Frame {
            channels: Vec::new(),
            plugin,
            index: self.plugins.len(),
            callback: "on_load",
            registrations: Some(Vec::new()),
            commands: Vec::new(),
            trees: Vec::new(),
            permissions: Default::default(),
            providing: None,
            provider_taken: self.provider.is_some(),
        };
        let (status, frame) = invoke(frame, || unsafe { load(&HOST, &info) });
        if status != abi::Status::OK {
            return Err(format!("on_load returned {}", status.0));
        }
        self.channels.install(frame.index, frame.channels);
        for (node, level) in frame.permissions {
            match self.permissions.entry(node) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(level);
                }
                std::collections::btree_map::Entry::Occupied(entry) => {
                    tracing::warn!(
                        plugin = id,
                        node = entry.key(),
                        "permission node already registered"
                    );
                }
            }
        }
        if let Some(provider) = frame.providing {
            self.provider = Some(provider);
        }
        self.commands.extend(frame.commands);
        self.trees.extend(frame.trees);
        self.plugins.push(frame.plugin);
        self.listeners.extend(frame.registrations.unwrap());
        Ok(())
    }

    fn open(&mut self, candidate: &manifest::Candidate) -> Result<(), String> {
        // 即使入口被拒绝，库的初始化器也可能已登记线程局部析构。
        // Even a rejected entry's library initializer may have registered thread-local destructors.
        let lib = ManuallyDrop::new(
            unsafe { libloading::Library::new(&candidate.library) }.map_err(|e| e.to_string())?,
        );
        let entry =
            unsafe { lib.get::<abi::EntryFn>(b"bamboo_plugin_v1\0") }.map_err(|e| e.to_string())?;
        unsafe {
            self.register_package(
                &candidate.manifest.id,
                &candidate.dir,
                entry(),
                candidate.extracted_pack.clone(),
            )
        }
    }

    /// 结束登记；没有成功装载的插件时不分配表。 / Finish registration, allocating no empty table.
    pub fn freeze(mut self) -> Option<HookTable> {
        if self.plugins.is_empty() {
            return None;
        }
        self.listeners
            .sort_by_key(|l| (l.kind, l.priority, l.plugin));
        let offsets = std::array::from_fn(|kind| {
            self.listeners
                .partition_point(|registration| usize::from(registration.kind) < kind)
        });
        let hook_mask = self
            .listeners
            .iter()
            .fold(self.channels.mask(), |mask, listener| {
                mask | (1u64 << listener.kind)
            });
        Some(HookTable {
            frozen: Arc::new(Frozen {
                channels: self.channels,
                executor: Default::default(),
                offsets,
                hook_mask,
                plugins: self.plugins.into_boxed_slice(),
                listeners: self.listeners.into_boxed_slice(),
                commands: self.commands.into_boxed_slice(),
                trees: self.trees.into_boxed_slice(),
                permissions: self.permissions,
                provider: self.provider,
                enabled: AtomicBool::new(false),
                stopped: AtomicBool::new(false),
                ready: AtomicBool::new(false),
            }),
            parity: false,
            #[cfg(feature = "test-observer")]
            observer: None,
        })
    }
}

/// 扫描指定的 plugins 目录，在调用线程装载、登记后冻结。
/// Discover, load and freeze plugins on the calling thread.
pub fn discover(directory: &Path) -> Option<HookTable> {
    let candidates = manifest::discover(directory);
    if candidates.is_empty() {
        return None;
    }
    let mut loader = Loader::default();
    for candidate in candidates {
        let id = &candidate.manifest.id;
        if let Some(dep) = candidate
            .manifest
            .dependencies
            .keys()
            .find(|dep| !loader.plugins.iter().any(|p| &p.id == *dep))
        {
            error!(plugin = %id, dependency = %dep, "required plugin did not load");
        } else if let Err(reason) = loader.open(&candidate) {
            error!(plugin = %id, %reason, "cannot load plugin");
        }
    }
    loader.freeze()
}

/// 成功装载的插件与不可变监听登记。 / Loaded plugins and immutable registrations.
#[derive(Clone)]
pub struct HookTable {
    frozen: Arc<Frozen>,
    parity: bool,
    #[cfg(feature = "test-observer")]
    observer: Option<Arc<EventObserver>>,
}

struct Frozen {
    channels: channels::Channels,
    executor: executor::Executor,
    offsets: [usize; abi::EVENT_COUNT + 1],
    hook_mask: u64,
    plugins: Box<[Arc<Plugin>]>,
    listeners: Box<[Registration]>,
    commands: Box<[Command]>,
    trees: Box<[CommandTree]>,
    permissions: std::collections::BTreeMap<String, u8>,
    provider: Option<permissions::Provider>,
    enabled: AtomicBool,
    stopped: AtomicBool,
    ready: AtomicBool,
}

#[cfg(feature = "test-observer")]
type EventObserver = dyn Fn(u16, bool) + Send + Sync;

impl HookTable {
    /// 所有启用回调均已返回。 / All enable callbacks have returned.
    pub fn ready(&self) -> bool {
        self.frozen.ready.load(Ordering::Acquire)
    }

    /// 对拍表不发布命令。 / Parity tables do not publish commands.
    pub fn parity(&self) -> bool {
        self.parity
    }

    /// 观察测试世界已经分发完的事件。 / Observe events after dispatch in test worlds.
    #[cfg(feature = "test-observer")]
    pub fn observe_events(&mut self, observer: impl Fn(u16, bool) + Send + Sync + 'static) {
        self.observer = Some(Arc::new(observer));
    }

    /// 成功装载的插件，按装载序排列。 / Plugins in load order.
    pub fn plugins(&self) -> &[Arc<Plugin>] {
        &self.frozen.plugins
    }
    /// 依次按种类、优先级、装载序、登记序排列。 / Kind, priority, load order, then registration order.
    pub fn listeners(&self) -> &[Registration] {
        &self.frozen.listeners
    }

    /// 至少有一个已登记监听器的事件位，在建岛时复制。
    /// Bits for events with registered listeners, copied when creating a region.
    pub fn hook_mask(&self) -> u64 {
        self.frozen.hook_mask
    }

    /// 指定事件的有序监听器；未知种类返回空切片。
    /// Ordered listeners of one event, or an empty slice for an unknown kind.
    pub fn listeners_for(&self, kind: u16) -> &[Registration] {
        let index = usize::from(kind);
        match self.frozen.offsets.get(index..index + 2) {
            Some([start, end]) => &self.frozen.listeners[*start..*end],
            _ => &[],
        }
    }

    /// 在世界主控线程上、第一刻开始前调用一次。 / Run once on the master before the first tick.
    pub fn enable(&self) {
        self.enable_with(&mut ());
    }

    /// 使用已打开世界的主控上下文。 / Enable with the opened world's master context.
    pub fn enable_with(&self, ctx: &mut dyn Context) {
        if self.frozen.enabled.swap(true, Ordering::AcqRel) {
            return;
        }
        for (i, p) in self.frozen.plugins.iter().enumerate() {
            self.lifecycle_context(i, true, ctx, p.enable);
        }
        self.frozen.ready.store(true, Ordering::Release);
    }
    /// 停用已启用的插件。 / Disable enabled plugins.
    pub fn disable(&self) {
        self.disable_with(&mut ());
    }

    /// 在最终存盘前逆序停用；仍在原生回调中的插件保持常驻。
    /// Disable in reverse before saving, retaining plugins still executing native code.
    pub fn disable_with(&self, ctx: &mut dyn Context) {
        if !self.frozen.enabled.load(Ordering::Acquire)
            || self.frozen.stopped.swap(true, Ordering::SeqCst)
        {
            return;
        }
        self.stop_async();
        for (i, p) in self.frozen.plugins.iter().enumerate().rev() {
            if let Some(callback) = runtime::busy(p) {
                tracing::warn!(
                    plugin = p.id(),
                    callback,
                    "plugin callback still running; skipping disable"
                );
            } else if !p.disabled() {
                self.lifecycle_context(i, false, ctx, p.disable);
            }
        }
    }
}

#[cfg(test)]
mod tests;
