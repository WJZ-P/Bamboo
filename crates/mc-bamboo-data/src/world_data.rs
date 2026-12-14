//! 当前线程在给哪个世界干活：那个世界这一代的标签和启动表。
//!
//! 标签和启动表的读者（`is_tagged`、`in_tag`、画和聊天类型的编号……）遍布各个 crate，
//! 手里没有世界可传。每一代数据拥有一份 [`WorldData`]，干活的线程在入口把它绑到线程上：
//!
//! ```text
//! let _bound = generation.world_data().bind();
//! ```
//!
//! 守卫析构时恢复进来之前的绑定，所以可以嵌套（一条线程先后给两个世界干活）。读的一侧是
//! 一次线程局部读。
//!
//! 没绑定就读：调试构建直接 panic（带线程名），靠测试把漏绑的线程入口抓出来；发布构建
//! 回落到内置表。只有两种线程放行、第一次读的时候自动绑内置表：进程的主线程（工具的
//! `main`，以及 `--test-threads 1` 时在主线程上跑的用例），和 libtest 给每个用例起的线程
//! （线程名是用例的路径，只有标识符和 `::`）。项目自己起的线程要么没名字、要么名字里带
//! `-`（`bamboo-island-0`、`tokio-runtime-worker`），都要绑定；新起的线程照这个规矩起名。
//!
//! Which world the current thread is working for: the tags and startup registries of that
//! world's generation.
//!
//! Readers of tags and startup registries (`is_tagged`, `in_tag`, the ids of paintings and
//! chat types...) are spread over every crate with no world to pass along. Each data
//! generation owns one [`WorldData`], and a working thread binds it at its entry. The guard
//! restores the previous binding when dropped, so bindings nest (one thread working for two
//! worlds in turn). A read is one thread-local load.
//!
//! Reading without a binding panics in debug builds (naming the thread) so tests catch a
//! thread entry that forgot to bind, and falls back to the built-in tables in release
//! builds. Only two kinds of thread are let through, binding the built-in tables on their
//! first read: the main thread of the process (the `main` of a tool, and tests run on the
//! main thread under `--test-threads 1`), and the threads libtest starts for each test
//! (named after the test path: identifiers and `::` only). Threads the project starts have
//! either no name or a name with a `-` (`bamboo-island-0`, `tokio-runtime-worker`) and must
//! bind; name new threads accordingly.

use std::{
    cell::{Cell, RefCell},
    marker::PhantomData,
    ops::Deref,
    ptr,
    sync::{Arc, PoisonError, RwLock},
};

use crate::{tag_set::TagSet, timeline::ClockSnapshot, world_registries::WorldRegistries};

/// 一个世界一代数据里随线程绑定的那部分。克隆是两次引用计数。
///
/// The part of one world generation that is bound to threads. A clone is two reference
/// counts.
#[derive(Debug, Clone)]
pub struct WorldData {
    pub tags: Arc<TagSet>,
    /// 包改过接入的启动表时才有；没有就是核心表。
    ///
    /// Present only when packs changed a wired startup table; absent means the core tables.
    pub registries: Option<Arc<WorldRegistries>>,
}

impl Default for WorldData {
    fn default() -> Self {
        Self::built_in()
    }
}

impl WorldData {
    /// 包改了时间线或时间线标签：环境属性要走通用采样器。
    ///
    /// Packs changed timelines or their tags, so environment attributes take the generic sampler.
    pub fn registries_have_timelines(&self) -> bool {
        self.registries
            .as_ref()
            .is_some_and(|registries| registries.timelines.is_some())
    }

    /// 内置的标签和核心启动表：没有数据包的世界用的那一份。
    ///
    /// The built-in tags and core startup tables: what a world without data packs uses.
    pub fn built_in() -> Self {
        Self {
            tags: Arc::clone(TagSet::built_in()),
            registries: None,
        }
    }

    /// 两份是不是同一代的同一份内容（按指针比）。
    ///
    /// Whether two values are the very same content (compared by pointer).
    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.tags, &other.tags)
            && match (&self.registries, &other.registries) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
    }

    /// 把这一份绑到当前线程，直到守卫析构。
    ///
    /// Bind this to the current thread until the guard is dropped.
    pub fn bind(&self) -> Bound {
        self.clone().into_bound()
    }

    /// 同 [`bind`](Self::bind)，不多克隆一次。
    ///
    /// Like [`bind`](Self::bind) without another clone.
    pub fn into_bound(self) -> Bound {
        let clocks = self.registries_have_timelines().then(|| {
            CLOCKS.with(|slot| {
                if self.is_current() {
                    slot.borrow().clone()
                } else {
                    slot.take()
                }
            })
        });
        Bound {
            restore: Some(install(Some(self))),
            clocks,
            built_in_scope: false,
            _not_send: PhantomData,
        }
    }

    /// 替换当前主控线程的读数，不改已经派发的岛和实体任务。
    /// Replace readings on the master thread without affecting dispatched work.
    pub fn refresh_clocks(&self, snapshot: ClockSnapshot) {
        if self.registries_have_timelines() && self.is_current() {
            CLOCKS.with(|clocks| clocks.replace(snapshot));
        }
    }

    /// 当前线程绑的是不是正好这一份。
    ///
    /// Whether the current thread is bound to exactly this.
    pub fn is_current(&self) -> bool {
        SLOTS
            .try_with(|slots| {
                ptr::eq(slots.tags.get(), Arc::as_ptr(&self.tags))
                    && ptr::eq(
                        slots.registries.get(),
                        self.registries.as_ref().map_or(ptr::null(), Arc::as_ptr),
                    )
            })
            .unwrap_or(false)
    }

    /// 当前线程还没绑这一份时才绑。已经绑着就不再套一层守卫：这样里面
    /// [`rebind`](Self::rebind) 换上的新一代不会被这一层的析构换回去。世界的各个入口用它。
    ///
    /// Bind only when the current thread is not bound to this already. No extra guard is
    /// stacked when it is, so a generation swapped in by [`rebind`](Self::rebind) inside is
    /// not undone by this level. The entry points of a world use it.
    pub fn ensure(&self) -> Option<Bound> {
        (!self.is_current()).then(|| self.bind())
    }

    /// 就地换掉当前线程的绑定：外层的守卫析构时照样恢复它进来之前的值。主控在刻中途
    /// 换代时用。当前线程没有绑定时什么都不做。
    ///
    /// Replace the binding of the current thread in place: an enclosing guard still restores
    /// what was bound before it. The master uses this when it swaps generations in the middle
    /// of a tick. Does nothing when the current thread has no binding.
    pub fn rebind(&self) {
        if bound() {
            retire(install(Some(self.clone())));
        }
    }
}

/// 当前线程的绑定：热路径只读这两个指针。空的标签指针表示没绑定；空的启动表指针表示核心
/// 表（或者没绑定）。
///
/// The binding of the current thread: the hot path reads only these two pointers. A null
/// tag pointer means unbound; a null registry pointer means the core tables (or unbound).
struct Slots {
    tags: Cell<*const TagSet>,
    registries: Cell<*const WorldRegistries>,
    /// 还活着的读句柄数。
    ///
    /// How many read handles are alive.
    handles: Cell<usize>,
    /// [`RETIRED`] 里有没有东西，句柄归零时才去看。
    ///
    /// Whether [`RETIRED`] holds anything; looked at only when the handles reach zero.
    retired: Cell<bool>,
}

/// 两个指针指着的那一份由它拥有，所以绑定期间指针一直有效。
///
/// Owns what the two pointers point at, so they stay valid for as long as the binding
/// lasts.
struct Owner(Cell<Option<WorldData>>);

impl Drop for Owner {
    fn drop(&mut self) {
        // 线程退出：别的线程局部析构函数再读时回到「没绑定」。
        // Thread exit: later thread-local destructors that read see "unbound" again.
        SLOTS.with(|slots| {
            slots.tags.set(ptr::null());
            slots.registries.set(ptr::null());
        });
    }
}

thread_local! {
    static SLOTS: Slots = const {
        Slots {
            tags: Cell::new(ptr::null()),
            registries: Cell::new(ptr::null()),
            handles: Cell::new(0),
            retired: Cell::new(false),
        }
    };
    /// [`bind_built_in`] 的守卫在这条线程上还活着几层。
    ///
    /// How many [`bind_built_in`] guards are alive on this thread.
    static BUILT_IN_SCOPES: Cell<u32> = const { Cell::new(0) };
    static CLOCKS: RefCell<ClockSnapshot> = const { RefCell::new(ClockSnapshot { end: 0, extra: None }) };
    static OWNER: Owner = const { Owner(Cell::new(None)) };
    /// 换下来的时候还有读句柄指着的那几份：留到句柄归零再放，所以句柄永远不会悬空。
    /// 正常代码里一直是空的（调试构建在换绑定时就断言没有活着的句柄）。
    ///
    /// Bindings replaced while a read handle still pointed at them: kept until the handles
    /// reach zero, so a handle never dangles. Always empty in correct code (debug builds
    /// assert that no handle is alive when a binding changes).
    static RETIRED: RefCell<Vec<WorldData>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn clock_ticks(key: &str, slot: Option<usize>) -> i64 {
    CLOCKS.with_borrow(|snapshot| {
        if key == "minecraft:the_end" {
            snapshot.end
        } else {
            slot.and_then(|i| snapshot.extra.as_deref()?.get(i))
                .map_or(0, |clock| clock.total_ticks)
        }
    })
}

/// 多了一个读句柄。
///
/// One more read handle.
#[inline]
fn handle_taken() {
    SLOTS.with(|slots| slots.handles.set(slots.handles.get() + 1));
}

/// 少了一个读句柄；归零时把攒着的旧绑定放掉。
///
/// One read handle fewer; at zero the retired bindings are freed.
#[inline]
fn handle_dropped() {
    let _ = SLOTS.try_with(|slots| {
        let left = slots.handles.get().saturating_sub(1);
        slots.handles.set(left);
        if left == 0 && slots.retired.get() {
            free_retired(slots);
        }
    });
}

#[cold]
#[inline(never)]
fn free_retired(slots: &Slots) {
    slots.retired.set(false);
    let retired = RETIRED
        .try_with(|retired| std::mem::take(&mut *retired.borrow_mut()))
        .unwrap_or_default();
    drop(retired);
}

/// 放掉一份换下来的绑定。还有读句柄活着时先攒着。
///
/// Let go of a replaced binding, keeping it while a read handle is alive.
fn retire(data: Option<WorldData>) {
    let Some(data) = data else { return };
    let held = SLOTS
        .try_with(|slots| slots.handles.get() != 0)
        .unwrap_or(false);
    if held {
        let _ = RETIRED.try_with(|retired| retired.borrow_mut().push(data));
        let _ = SLOTS.try_with(|slots| slots.retired.set(true));
    }
}

/// 换当前线程的绑定，返回换下来的那一份。
///
/// Change the binding of the current thread, returning the one it replaces.
fn install(data: Option<WorldData>) -> Option<WorldData> {
    debug_assert_eq!(
        SLOTS.try_with(|slots| slots.handles.get()).unwrap_or(0),
        0,
        "a tag or registry handle is still alive while the world data binding changes"
    );
    let tags = data
        .as_ref()
        .map_or(ptr::null(), |data| Arc::as_ptr(&data.tags));
    let registries = data
        .as_ref()
        .and_then(|data| data.registries.as_ref())
        .map_or(ptr::null(), Arc::as_ptr);
    match OWNER.try_with(|owner| owner.0.replace(data)) {
        Ok(previous) => {
            SLOTS.with(|slots| {
                slots.tags.set(tags);
                slots.registries.set(registries);
            });
            previous
        }
        // 线程正在退出、所有者已经析构：不再绑定。
        // The thread is exiting and the owner is gone: bind nothing any more.
        Err(_) => None,
    }
}

/// 当前线程有没有绑定。
///
/// Whether the current thread has a binding.
pub fn bound() -> bool {
    !SLOTS.with(|slots| slots.tags.get()).is_null()
}

/// 当前线程绑定的那一份；没绑定是 `None`。
///
/// What the current thread is bound to; `None` when unbound.
pub fn current() -> Option<WorldData> {
    OWNER
        .try_with(|owner| {
            let data = owner.0.take();
            let copy = data.clone();
            owner.0.set(data);
            copy
        })
        .ok()
        .flatten()
}

/// 不用绑定就能读的线程：主线程，和 libtest 给用例起的线程（线程名是用例的路径，只有
/// 标识符和 `::`）。项目起的工作线程没有名字或者名字里带 `-`，不在其中。
///
/// Threads that may read without binding: the main thread, and the threads libtest starts
/// for tests (named after the test path: identifiers and `::` only). The worker threads the
/// project starts have no name or a name with a `-` and are not among them.
#[cfg(debug_assertions)]
fn unchecked_thread() -> bool {
    std::thread::current().name().is_some_and(|name| {
        name.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == ':')
    })
}

/// 没绑定就读了。调试构建里只有主线程和测试线程放行（自动绑内置表），别的线程 panic；
/// 发布构建绑上内置表接着跑。
///
/// A read without a binding. Debug builds let only the main thread and test threads through
/// (binding the built-in tables) and panic on any other thread; release builds bind the
/// built-in tables and carry on.
#[cold]
#[inline(never)]
fn unbound() -> *const TagSet {
    #[cfg(debug_assertions)]
    assert!(
        unchecked_thread(),
        "thread {:?} read tags or startup registries without binding world data: bind the \
         world's generation at this thread's entry (`WorldData::bind`), or call \
         `mc_bamboo_data::world_data::bind_built_in()` when the thread works for no world",
        std::thread::current().name().unwrap_or("<unnamed>")
    );
    drop(install(Some(WorldData::built_in())));
    let tags = SLOTS.with(|slots| slots.tags.get());
    if tags.is_null() {
        // 线程正在退出，绑不上了。
        // The thread is exiting and can bind nothing.
        Arc::as_ptr(TagSet::built_in())
    } else {
        tags
    }
}

#[inline]
fn tags_pointer() -> *const TagSet {
    // 进程里没有包编译出来的标签集时，每条线程读到的都是内置的那一份，不用读线程局部。
    // 调试构建不走这条近路（没绑定的线程才抓得到），改成核对近路和绑定说的是同一份。
    // While no set compiled from packs is alive in the process every thread reads the
    // built-in one, without touching the thread-local. Debug builds skip the shortcut (so
    // that an unbound thread is still caught) and check instead that the shortcut and the
    // binding agree.
    let everyone = crate::tag_set::everyone();
    if cfg!(not(debug_assertions)) && !everyone.is_null() {
        return everyone;
    }
    let tags = SLOTS.with(|slots| slots.tags.get());
    let tags = if tags.is_null() { unbound() } else { tags };
    debug_assert!(
        everyone.is_null() || everyone == tags,
        "a thread is bound to a compiled tag set while lookups shortcut to the built-in one"
    );
    tags
}

/// 条目 `id` 在不在当前世界第 `group` 组的第 `tag` 个标签里。热路径：一次原子读（进程里
/// 有包编译出来的标签集时再加一次线程局部读）、两次下标、一次位测试。
///
/// Whether entry `id` is in tag `tag` of group `group` in the bound world. The hot path:
/// one atomic load (plus one thread-local load while a set compiled from packs is alive in
/// the process), two indexes and one bit test.
#[inline]
pub fn tagged(group: usize, tag: usize, id: usize) -> bool {
    // SAFETY: 指针指着当前线程的所有者槽拥有的那一份（或者进程共用的内置那一份），这个
    // 引用不活过这次调用，期间绑定不会变。
    // SAFETY: the pointer targets what this thread's owner slot holds (or the built-in set
    // shared by the process); the reference does not outlive this call, during which the
    // binding cannot change.
    unsafe { &*tags_pointer() }.contains(group, tag, id)
}

/// 当前世界的标签。句柄不要留过这一段代码：绑定不该在句柄活着的时候换掉（守卫析构、
/// [`WorldData::rebind`]），调试构建在换绑定时断言没有活着的句柄。发布构建里真换了的话，
/// 句柄接着读它拿到时的那一份（换下来的那份留到句柄都放掉才释放），不会悬空。
///
/// The tags of the bound world. Do not keep the handle beyond the code at hand: a binding
/// should not change (a guard dropped, [`WorldData::rebind`]) while a handle is alive, and
/// debug builds assert so when it changes. Should it happen in a release build, the handle
/// keeps reading the set it was taken from (the replaced binding is kept until every handle
/// is gone), so it never dangles.
#[inline]
pub fn active_tags() -> ActiveTags {
    ActiveTags::new(tags_pointer())
}

/// 当前世界的启动表；核心世界是 `None`。句柄的规矩同 [`active_tags`]。
///
/// The startup tables of the bound world; `None` for a core world. The handle follows the
/// rules of [`active_tags`].
#[inline]
pub fn active_registries() -> Option<ActiveRegistries> {
    let registries = SLOTS.with(|slots| slots.registries.get());
    if registries.is_null() {
        // 没绑定和核心世界都是空指针。调试构建里把没绑定的读抓出来。
        // Unbound and a core world are both null. Debug builds catch the unbound read.
        #[cfg(debug_assertions)]
        if !bound() {
            unbound();
        }
        return None;
    }
    handle_taken();
    Some(ActiveRegistries { registries })
}

/// [`active_tags`] 给的读句柄，解引用成 [`TagSet`]。不能发到别的线程。
///
/// The read handle [`active_tags`] gives, dereferencing to [`TagSet`]. It cannot be sent to
/// another thread.
pub struct ActiveTags {
    set: *const TagSet,
}

impl ActiveTags {
    #[inline]
    fn new(set: *const TagSet) -> Self {
        handle_taken();
        Self { set }
    }
}

impl Deref for ActiveTags {
    type Target = TagSet;

    #[inline]
    fn deref(&self) -> &TagSet {
        // SAFETY: 句柄活着的时候这一份一直有人拥有：要么是当前线程的所有者槽或者外层的
        // 守卫，要么是换下来以后攒在 `RETIRED` 里（句柄归零才放）。
        // SAFETY: the set stays owned for as long as the handle lives: by this thread's
        // owner slot or an enclosing guard, or by `RETIRED` once replaced (freed only when
        // the handles reach zero).
        unsafe { &*self.set }
    }
}

impl Drop for ActiveTags {
    #[inline]
    fn drop(&mut self) {
        handle_dropped();
    }
}

/// 一个标签的条目 ID，借着当前线程的绑定。解引用成 `[i32]`。
///
/// The entry ids of one tag, borrowed from the binding of the current thread.
/// Dereferences to `[i32]`.
pub struct TagIds {
    ids: *const [i32],
    _tags: ActiveTags,
}

impl TagIds {
    /// 在当前世界的标签里按注册表名和标签名查。
    ///
    /// Look up by registry name and tag name in the tags of the bound world.
    pub fn find(registry: &str, tag: &str) -> Option<Self> {
        let tags = active_tags();
        let ids: *const [i32] = &tags.find(registry, tag)?.ids[..];
        Some(Self { ids, _tags: tags })
    }
}

impl Deref for TagIds {
    type Target = [i32];

    #[inline]
    fn deref(&self) -> &[i32] {
        // SAFETY: 切片在 `_tags` 指着的那一份里，同 `ActiveTags::deref`。
        // SAFETY: the slice lives in the set `_tags` points at; see `ActiveTags::deref`.
        unsafe { &*self.ids }
    }
}

impl std::fmt::Debug for TagIds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.deref().fmt(f)
    }
}

impl PartialEq for TagIds {
    fn eq(&self, other: &Self) -> bool {
        self.deref() == other.deref()
    }
}

/// [`active_registries`] 给的读句柄，解引用成 [`WorldRegistries`]。
///
/// The read handle [`active_registries`] gives, dereferencing to [`WorldRegistries`].
pub struct ActiveRegistries {
    registries: *const WorldRegistries,
}

impl Deref for ActiveRegistries {
    type Target = WorldRegistries;

    #[inline]
    fn deref(&self) -> &WorldRegistries {
        // SAFETY: 同 `ActiveTags::deref`。
        // SAFETY: as for `ActiveTags::deref`.
        unsafe { &*self.registries }
    }
}

impl Drop for ActiveRegistries {
    #[inline]
    fn drop(&mut self) {
        handle_dropped();
    }
}

/// 一次绑定的守卫：析构时恢复进来之前的绑定。不能发到别的线程，也不能留过 `.await`。
///
/// The guard of one binding: dropping it restores what was bound before. It cannot be sent
/// to another thread or held across an `.await`.
#[must_use = "the binding ends when this guard is dropped"]
pub struct Bound {
    /// `None`：这个守卫什么都没绑（[`Carried`] 里是空的）。
    ///
    /// `None`: this guard bound nothing (an empty [`Carried`]).
    restore: Option<Option<WorldData>>,
    clocks: Option<ClockSnapshot>,
    /// 这个守卫来自 [`bind_built_in`]。 / This guard comes from [`bind_built_in`].
    built_in_scope: bool,
    _not_send: PhantomData<*const ()>,
}

impl Bound {
    /// 将本刻时钟页和标签绑定在同一个作用域，退出时恢复上一份。
    /// Scope this tick's clock page with the tags, restoring the prior page on exit.
    pub fn with_clocks(mut self, snapshot: ClockSnapshot) -> Self {
        let old = CLOCKS.with(|clocks| clocks.replace(snapshot));
        self.clocks.get_or_insert(old);
        self
    }
}

impl Drop for Bound {
    fn drop(&mut self) {
        if let Some(previous) = self.clocks.take() {
            let _ = CLOCKS.try_with(|clocks| clocks.replace(previous));
        }
        if let Some(previous) = self.restore.take() {
            retire(install(previous));
        }
        if self.built_in_scope {
            let _ = BUILT_IN_SCOPES.try_with(|scopes| scopes.set(scopes.get().saturating_sub(1)));
        }
    }
}

/// 把内置的标签和核心启动表绑到当前线程：不替哪个世界干活的线程用（世界生成、进程级
/// 缓存的预热、测试自己起的线程）。
///
/// Bind the built-in tags and core startup tables to the current thread: for threads that
/// work for no world (world generation, warming process-wide caches, threads a test
/// starts).
pub fn bind_built_in() -> Bound {
    let mut bound = WorldData::built_in().into_bound();
    bound.built_in_scope = true;
    BUILT_IN_SCOPES.with(|scopes| scopes.set(scopes.get() + 1));
    bound
}

/// 当前线程是不是在 [`bind_built_in`] 的作用域里：世界生成这类不替哪个世界干活的线程。自动
/// 绑上内置表的线程（主线程、测试线程）不算。
///
/// Whether the current thread is inside a [`bind_built_in`] scope: a thread such as world
/// generation that works for no world. Threads that got the built-in tables bound automatically
/// (the main thread, test threads) do not count.
pub fn in_built_in_scope() -> bool {
    BUILT_IN_SCOPES.with(Cell::get) != 0
}

/// 当前线程的绑定，准备带到它起的线程上（实体并行池、换栈执行）。
///
/// The binding of the current thread, to be carried to a thread it starts (the parallel
/// entity pool, running on another stack).
pub fn carry() -> Carried {
    let data = current();
    #[cfg(debug_assertions)]
    let data = data.or_else(|| unchecked_thread().then(WorldData::built_in));
    let clocks = data
        .as_ref()
        .filter(|world| world.registries_have_timelines())
        .map(|_| CLOCKS.with_borrow(Clone::clone));
    Carried(data, clocks)
}

/// [`carry`] 带过来的绑定。起它的线程没绑定时是空的，绑它等于什么都不做。
///
/// A binding brought over by [`carry`]. Empty when the starting thread was unbound, in
/// which case binding it does nothing.
#[derive(Debug, Clone)]
pub struct Carried(Option<WorldData>, Option<ClockSnapshot>);

impl Carried {
    /// 绑到当前线程，直到守卫析构。
    ///
    /// Bind to the current thread until the guard is dropped.
    pub fn bind(&self) -> Bound {
        match &self.0 {
            Some(data) => match &self.1 {
                Some(clocks) => data.bind().with_clocks(clocks.clone()),
                None => data.bind(),
            },
            None => Bound {
                restore: None,
                clocks: None,
                built_in_scope: false,
                _not_send: PhantomData,
            },
        }
    }
}

/// 一个世界「现在这一代」的单元格：世界线程换代时发布，后台线程和连接任务每干一件活
/// 绑一次，干完就放，所以旧的一代不会被空着的线程拿住。
///
/// The cell of a world's "current generation": the world thread publishes on every swap,
/// and background threads and connection tasks bind once per piece of work and let go
/// afterwards, so an idle thread never keeps an old generation alive.
#[derive(Debug, Default)]
pub struct Shared(RwLock<WorldData>);

impl Shared {
    pub fn new(data: WorldData) -> Arc<Self> {
        Arc::new(Self(RwLock::new(data)))
    }

    /// 换成新的一代。
    ///
    /// Switch to a new generation.
    pub fn publish(&self, data: &WorldData) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = data.clone();
    }

    /// 现在这一代。
    ///
    /// The current generation.
    pub fn get(&self) -> WorldData {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// 把现在这一代绑到当前线程，直到守卫析构。
    ///
    /// Bind the current generation to the current thread until the guard is dropped.
    pub fn bind(&self) -> Bound {
        self.get().into_bound()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tag_set::built_in_table;

    fn with_tag(name: &str, ids: Vec<i32>) -> WorldData {
        let mut table = built_in_table();
        let block = table
            .iter_mut()
            .find(|(registry, _)| registry == "minecraft:block")
            .expect("有方块标签");
        block.1.push((name.to_owned(), ids));
        WorldData {
            tags: Arc::new(TagSet::from_table(table).unwrap()),
            registries: None,
        }
    }

    fn has(name: &str) -> bool {
        active_tags().find("minecraft:block", name).is_some()
    }

    /// 有包编译出来的标签集活着时，查询不能抄近路读内置的那一份；近路指着的只能是内置
    /// 的那一份。
    ///
    /// While a set compiled from packs is alive, lookups must not shortcut to the built-in
    /// set; and the shortcut can only ever point at the built-in set.
    #[test]
    fn the_built_in_shortcut_is_off_while_a_compiled_set_is_alive() {
        let built_in = Arc::as_ptr(TagSet::built_in());
        let data = with_tag("test:shortcut", vec![1]);
        assert!(crate::tag_set::everyone().is_null());
        {
            let _bound = data.bind();
            assert!(has("test:shortcut"));
            assert!(crate::in_tag("minecraft:block", "test:shortcut", 1));
        }
        drop(data);
        // 别的用例可能也拿着编译出来的标签集，所以这里只能是空或者内置的那一份。
        // Other tests may hold compiled sets too, so it is null or the built-in set here.
        let everyone = crate::tag_set::everyone();
        assert!(everyone.is_null() || everyone == built_in);
    }

    /// 绑定可以嵌套，守卫析构时回到进来之前的那一份；就地换绑定以后外层守卫照样恢复。
    ///
    /// Bindings nest and a dropped guard restores what was bound before; after an in-place
    /// rebind the enclosing guard still restores.
    #[test]
    fn bindings_nest_and_restore() {
        let a = with_tag("test:a", vec![1]);
        let b = with_tag("test:b", vec![2]);
        let c = with_tag("test:c", vec![3]);
        {
            let _outer = a.bind();
            assert!(has("test:a") && !has("test:b"));
            {
                let _inner = b.bind();
                assert!(has("test:b") && !has("test:a"));
                c.rebind();
                assert!(has("test:c") && !has("test:b"));
                assert!(current().is_some_and(|data| data.same(&c)));
            }
            assert!(has("test:a") && !has("test:c"));
            assert!(crate::in_tag("minecraft:block", "test:a", 1));
        }
        assert!(!has("test:a"));
    }

    /// 没有线程再绑定、也没人拿着时，一代的标签就释放了。
    ///
    /// Once no thread binds a generation and nobody holds it, its tags are freed.
    #[test]
    fn an_unbound_generation_is_freed() {
        let data = with_tag("test:freed", vec![4]);
        let weak = Arc::downgrade(&data.tags);
        let shared = Shared::new(data.clone());
        let guard = shared.bind();
        drop(data);
        shared.publish(&WorldData::built_in());
        assert!(weak.upgrade().is_some(), "绑着的时候还在");
        assert!(has("test:freed"));
        drop(guard);
        assert!(weak.upgrade().is_none(), "没人绑以后释放");
    }

    /// 两条线程各绑各的世界，各读各的；绑定可以带到自己起的线程上。
    ///
    /// Two threads bound to different worlds each read their own, and a binding can be
    /// carried to a thread the bound one starts.
    #[test]
    fn threads_read_their_own_world() {
        let a = with_tag("test:left", vec![1]);
        let b = with_tag("test:right", vec![2]);
        std::thread::scope(|scope| {
            let left = scope.spawn(|| {
                let _bound = a.bind();
                let carried = carry();
                let inner = std::thread::scope(|scope| {
                    scope
                        .spawn(move || {
                            let _bound = carried.bind();
                            has("test:left") && !has("test:right")
                        })
                        .join()
                        .unwrap()
                });
                inner && has("test:left") && !has("test:right")
            });
            let right = scope.spawn(|| {
                let _bound = b.bind();
                has("test:right") && !has("test:left")
            });
            assert!(left.join().unwrap());
            assert!(right.join().unwrap());
        });
    }

    /// 工作线程（名字里带 `-`，或者没名字）没绑定就查标签：调试构建 panic，带上线程名；发布构建
    /// 回落到内置表。
    ///
    /// A worker thread (a `-` in its name, or no name) that reads tags unbound panics in debug
    /// builds, naming the thread, and falls back to the built-in tables in release builds.
    #[test]
    fn an_unbound_thread_is_caught_in_debug_builds() {
        let read = || {
            let fall = crate::damage_type_id("minecraft:fall").expect("有摔落伤害");
            crate::in_tag("minecraft:damage_type", "minecraft:is_fall", fall)
        };
        let registries = || active_registries().is_none();
        for (name, outcome) in [
            (
                "bamboo-forgot-to-bind",
                spawn_named("bamboo-forgot-to-bind", read),
            ),
            (
                "bamboo-forgot-registries",
                spawn_named("bamboo-forgot-registries", registries),
            ),
        ] {
            if cfg!(debug_assertions) {
                let message = outcome.expect_err("调试构建里没绑定就读要 panic");
                assert!(message.contains(name), "{message}");
                assert!(message.contains("without binding world data"), "{message}");
            } else {
                assert_eq!(outcome, Ok(true));
            }
        }
        // 没名字的线程（`std::thread::spawn`、`thread::scope`）一样被抓到。
        // A thread without a name (`std::thread::spawn`, `thread::scope`) is caught too.
        let unnamed = std::thread::spawn(read).join();
        assert_eq!(unnamed.is_err(), cfg!(debug_assertions));
        // 名字像用例路径的线程（集成测试最外层的用例只有函数名）和主线程放行。
        // A thread named like a test path (a top-level test of an integration test file has
        // just the function name) and the main thread are let through.
        for name in ["a_top_level_test", "module::tests::a_unit_test", "main"] {
            assert_eq!(spawn_named(name, read), Ok(true), "{name}");
        }
        // 绑了就不 panic。
        // Bound, it does not panic.
        let bound = spawn_named("bamboo-bound", move || {
            let _bound = bind_built_in();
            read() && registries()
        });
        assert_eq!(bound, Ok(true));
        // 空的 `Carried` 什么都不绑：照样被抓到。
        // An empty `Carried` binds nothing and is caught all the same.
        let carried = spawn_named("bamboo-carrier", carry).expect("carry 不读表");
        let empty = spawn_named("bamboo-carried-nothing", move || {
            let _bound = carried.bind();
            read()
        });
        assert_eq!(empty.is_err(), cfg!(debug_assertions));
    }

    fn spawn_named<T: Send + 'static>(
        name: &str,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, String> {
        std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(work)
            .unwrap()
            .join()
            .map_err(|panic| {
                panic
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| panic.downcast_ref::<&str>().map(|text| (*text).to_owned()))
                    .unwrap_or_default()
            })
    }

    /// 测试线程第一次读时自动绑内置表。
    ///
    /// A test thread binds the built-in tables on its first read.
    #[test]
    fn a_test_thread_binds_the_built_in_tables_on_first_read() {
        let fall = crate::damage_type_id("minecraft:fall").expect("有摔落伤害");
        assert!(crate::in_tag(
            "minecraft:damage_type",
            "minecraft:is_fall",
            fall
        ));
        // 发布构建在进程里没有包编译的标签集时抄近路直接读内置的那一份，不绑。
        // Release builds shortcut to the built-in set while no compiled set is alive in the
        // process, and bind nothing then.
        assert!(current().is_none_or(|data| data.same(&WorldData::built_in())));
        assert!(cfg!(not(debug_assertions)) || current().is_some());
        assert!(active_registries().is_none());
    }
}
