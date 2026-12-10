//! 插件的发现、装载和生命周期。 / Native plugin discovery and lifecycle.
mod logging;
mod manifest;

use mc_bamboo_plugin_abi as abi;
use std::{
    cell::RefCell,
    mem::ManuallyDrop,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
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
    id: String,
    disabled: AtomicBool,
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

    fn result(&self, callback: &str, status: abi::Status) {
        if status != abi::Status::OK {
            self.disabled.store(true, Ordering::Release);
            error!(plugin = %self.id, callback, status = status.0, panicked = (status == abi::Status::PANICKED), "plugin callback failed");
        }
    }
}

struct Frame {
    plugin: Arc<Plugin>,
    index: usize,
    callback: &'static str,
    registrations: Option<Vec<Registration>>,
}

thread_local! { static CURRENT: RefCell<Option<Frame>> = const { RefCell::new(None) }; }

/// 崩溃报告可读取本线程的插件和回调。 / Current plugin and callback for thread diagnostics.
pub fn current_callback() -> Option<(String, &'static str)> {
    CURRENT.with_borrow(|frame| frame.as_ref().map(|f| (f.plugin.id.clone(), f.callback)))
}

fn invoke(frame: Frame, call: impl FnOnce() -> abi::Status) -> (abi::Status, Frame) {
    let previous = CURRENT.replace(Some(frame));
    let status = call();
    let completed = CURRENT
        .replace(previous)
        .expect("回调上下文 / active callback");
    completed.plugin.result(completed.callback, status);
    (status, completed)
}

unsafe extern "C" fn log(level: u8, text: abi::Str) {
    let sites = CURRENT.with_borrow(|f| f.as_ref().map(|f| f.plugin.logs));
    if let Some(sites) = sites
        && let Some(message) = unsafe { text.as_str() }
    {
        sites.write(level, message);
    }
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
        if kind > abi::BLOCK_PLACE || priority > abi::MONITOR || flags & !abi::IGNORE_CANCELLED != 0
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
};

/// 在世界打开前暂存登记，供动态装载和进程内测试共用。
/// Load-time builder shared by dynamic discovery and in-process tests.
#[derive(Default)]
pub struct Loader {
    plugins: Vec<Arc<Plugin>>,
    listeners: Vec<Registration>,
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
        if !manifest::valid_id(id) || self.plugins.iter().any(|p| p.id == id) {
            return Err(format!("invalid or duplicate plugin id: {id}"));
        }
        let dir = std::path::absolute(dir).map_err(|e| e.to_string())?;
        let dir = dir.to_str().ok_or("plugin directory is not valid UTF-8")?;
        if ptr.is_null()
            || unsafe { ptr.cast::<u32>().read() } < size_of::<abi::PluginDescriptor>() as u32
        {
            return Err("missing or truncated plugin descriptor".into());
        }
        let desc = unsafe { &*ptr };
        if (desc.abi_major, desc.abi_minor) != (abi::ABI_MAJOR, abi::ABI_MINOR) {
            return Err(format!(
                "plugin ABI {}.{} does not match host {}.{}",
                desc.abi_major,
                desc.abi_minor,
                abi::ABI_MAJOR,
                abi::ABI_MINOR
            ));
        }
        let load = desc.on_load.ok_or("missing on_load")?;
        let enable = desc.on_enable.ok_or("missing on_enable")?;
        let disable = desc.on_disable.ok_or("missing on_disable")?;
        let plugin = Arc::new(Plugin {
            id: id.to_owned(),
            logs: logging::LogSites::for_id(id),
            disabled: AtomicBool::new(false),
            enable,
            disable,
        });
        let info = abi::LoadInfo {
            size: size_of::<abi::LoadInfo>() as u32,
            plugin_dir: abi::Str::borrowed(dir),
        };
        let frame = Frame {
            plugin,
            index: self.plugins.len(),
            callback: "on_load",
            registrations: Some(Vec::new()),
        };
        let (status, frame) = invoke(frame, || unsafe { load(&HOST, &info) });
        if status != abi::Status::OK {
            return Err(format!("on_load returned {}", status.0));
        }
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
        unsafe { self.register(&candidate.manifest.id, &candidate.dir, entry()) }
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
            .fold(0, |mask, listener| mask | (1u64 << listener.kind));
        Some(HookTable {
            offsets,
            hook_mask,
            plugins: self.plugins.into_boxed_slice(),
            listeners: self.listeners.into_boxed_slice(),
            phase: Phase::Loaded,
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

#[derive(PartialEq, Eq)]
enum Phase {
    Loaded,
    Enabled,
    Stopped,
}

/// 成功装载的插件与不可变监听登记。 / Loaded plugins and immutable registrations.
pub struct HookTable {
    offsets: [usize; abi::BLOCK_PLACE as usize + 2],
    hook_mask: u64,
    plugins: Box<[Arc<Plugin>]>,
    listeners: Box<[Registration]>,
    phase: Phase,
}

impl HookTable {
    /// 成功装载的插件，按装载序排列。 / Plugins in load order.
    pub fn plugins(&self) -> &[Arc<Plugin>] {
        &self.plugins
    }
    /// 依次按种类、优先级、装载序、登记序排列。 / Kind, priority, load order, then registration order.
    pub fn listeners(&self) -> &[Registration] {
        &self.listeners
    }

    /// 至少有一个已登记监听器的事件位，在建岛时复制。
    /// Bits for events with registered listeners, copied when creating a region.
    pub fn hook_mask(&self) -> u64 {
        self.hook_mask
    }

    /// 指定事件的有序监听器；未知种类返回空切片。
    /// Ordered listeners of one event, or an empty slice for an unknown kind.
    pub fn listeners_for(&self, kind: u16) -> &[Registration] {
        let index = usize::from(kind);
        match self.offsets.get(index..index + 2) {
            Some([start, end]) => &self.listeners[*start..*end],
            _ => &[],
        }
    }

    /// 在世界主控线程上、第一刻开始前调用一次。 / Run once on the master before the first tick.
    pub fn enable(&mut self) {
        if self.phase != Phase::Loaded {
            return;
        }
        self.phase = Phase::Enabled;
        for (index, plugin) in self.plugins.iter().enumerate() {
            self.lifecycle(index, plugin, "on_enable", plugin.enable);
        }
    }

    /// 岛交回之后、最后一次存盘之前逆序停用。 / Disable in reverse order before final save.
    pub fn disable(&mut self) {
        if self.phase != Phase::Enabled {
            return;
        }
        self.phase = Phase::Stopped;
        for (index, plugin) in self.plugins.iter().enumerate().rev() {
            if !plugin.disabled() {
                self.lifecycle(index, plugin, "on_disable", plugin.disable);
            }
        }
    }

    fn lifecycle(
        &self,
        index: usize,
        plugin: &Arc<Plugin>,
        callback: &'static str,
        call: abi::LifecycleFn,
    ) {
        let frame = Frame {
            plugin: Arc::clone(plugin),
            index,
            callback,
            registrations: None,
        };
        invoke(frame, || unsafe { call() });
    }
}

#[cfg(test)]
mod tests;
