//! 现在生效的标签：内置的（生成器导出的 [`tags::TAG_GROUPS`]），或者数据包覆盖以后重算的
//! 一份。
//!
//! 标签查询遍布各个 crate，手里没有上下文可传，所以「现在生效的那一份」是进程里的一个
//! 指针：读是一次原子读加下标和位测试，`/reload` 换代时整份换掉。换下来的那一份不释放
//! （还有读者拿着 `&'static`），大小在百 KB 量级；内容和以前装过的一样时重用那一份，所以
//! 占的份数是出现过的不同内容数，不是重载次数。
//!
//! 世界生成不读这里：它直接读内置的 [`tags::TAG_GROUPS`]，同一个种子生成的世界不随数据包
//! 变。
//!
//! The tags in effect: the built-in ones (the generator's [`tags::TAG_GROUPS`]) or a set
//! rebuilt after data packs override them.
//!
//! Tag lookups are spread over every crate with no context to pass along, so "the set in
//! effect" is one pointer in the process: a read is an atomic load plus an index and a bit
//! test, and a `/reload` swaps the whole set. A replaced set is never freed (readers hold
//! `&'static`) and is on the order of a hundred kilobytes; a table whose content was
//! installed before reuses that set, so the number of sets is the number of distinct
//! contents seen, not the number of reloads.
//!
//! World generation does not read this: it reads the built-in [`tags::TAG_GROUPS`]
//! directly, so a seed generates the same world whatever the data packs say.

use std::{
    collections::HashMap,
    sync::{
        LazyLock, Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

use crate::{Tag, TagGroup, tags};

/// 一个标签文件的原文：名字和条目。条目里 `#` 开头是引用别的标签，末尾的 `?` 是
/// `required: false`，名字都带命名空间。
///
/// One raw tag file: its name and entries. A leading `#` references another tag, a
/// trailing `?` means `required: false`, and every name carries its namespace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TagSource {
    pub name: &'static str,
    pub entries: &'static [&'static str],
}

/// 一个注册表下全部标签文件的原文，顺序和 [`tags::TAG_GROUPS`] 里那一组相同。
///
/// Every raw tag file of one registry, in the order of its group in
/// [`tags::TAG_GROUPS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TagSourceGroup {
    pub registry: &'static str,
    pub tags: &'static [TagSource],
}

/// 一份生效的标签：和 [`tags::TAG_GROUPS`] 同样形状的表（内置的组和标签下标不变，数据包
/// 新加的标签接在各组后面），外加每个标签一份按条目 ID 编号的位集。
///
/// One set of tags in effect: a table shaped like [`tags::TAG_GROUPS`] (built-in groups
/// and tag indexes unchanged, tags added by data packs appended to their group) plus one
/// bitset over entry ids per tag.
pub struct TagSet {
    /// 可以直接发给客户端（`update_tags`）。
    ///
    /// Ready to send to clients (`update_tags`).
    pub groups: &'static [TagGroup],
    /// 和 `groups` 对齐：`bits[组][标签]`。
    ///
    /// Parallel to `groups`: `bits[group][tag]`.
    bits: Vec<Vec<Box<[u64]>>>,
    /// 注册表名 → （组下标，标签名 → 标签下标）。
    ///
    /// Registry name → (group index, tag name → tag index).
    names: HashMap<&'static str, (usize, HashMap<&'static str, usize>)>,
    /// 每装一份加一；内置的是 0。按标签预算了东西的缓存用它判断失效。
    ///
    /// Incremented with every installed set; the built-in one is 0. Caches derived from
    /// tags use it to tell when they are stale.
    pub generation: u64,
}

fn bitset(ids: &[i32]) -> Box<[u64]> {
    let words = ids
        .iter()
        .filter(|&&id| id >= 0)
        .map(|&id| id as usize / 64 + 1)
        .max()
        .unwrap_or(0);
    let mut bits = vec![0_u64; words];
    for &id in ids.iter().filter(|&&id| id >= 0) {
        bits[id as usize / 64] |= 1 << (id as usize % 64);
    }
    bits.into_boxed_slice()
}

impl TagSet {
    /// 把一张表预编译成位集和名字索引。
    ///
    /// Precompile one table into bitsets and the name index.
    fn compile(groups: &'static [TagGroup], generation: u64) -> Self {
        let bits = groups
            .iter()
            .map(|group| group.tags.iter().map(|tag| bitset(tag.ids)).collect())
            .collect();
        let names = groups
            .iter()
            .enumerate()
            .map(|(index, group)| {
                let tags = group
                    .tags
                    .iter()
                    .enumerate()
                    .map(|(tag_index, tag)| (tag.name, tag_index))
                    .collect();
                (group.registry, (index, tags))
            })
            .collect();
        Self {
            groups,
            bits,
            names,
            generation,
        }
    }

    /// 条目 `id` 在不在第 `group` 组的第 `tag` 个标签里。热路径：两次下标加一次位测试。
    ///
    /// Whether entry `id` is in tag `tag` of group `group`. The hot path: two indexes and
    /// one bit test.
    #[inline]
    pub fn contains(&self, group: usize, tag: usize, id: usize) -> bool {
        self.bits
            .get(group)
            .and_then(|tags| tags.get(tag))
            .and_then(|bits| bits.get(id / 64))
            .is_some_and(|word| word & (1 << (id % 64)) != 0)
    }

    /// 按注册表名和标签名查一个标签。
    ///
    /// Look a tag up by registry name and tag name.
    pub fn find(&self, registry: &str, tag: &str) -> Option<&'static Tag> {
        let (group, tags) = self.names.get(registry)?;
        self.groups[*group].tags.get(*tags.get(tag)?)
    }

    /// 一个注册表的那一组；没有标签的注册表是 `None`。
    ///
    /// The group of one registry; `None` for a registry without tags.
    pub fn group(&self, registry: &str) -> Option<&'static TagGroup> {
        let (group, _) = self.names.get(registry)?;
        self.groups.get(*group)
    }

    /// 同 [`crate::in_tag`]。
    ///
    /// Same as [`crate::in_tag`].
    pub fn in_tag(&self, registry: &str, tag: &str, id: i32) -> bool {
        let Ok(id) = usize::try_from(id) else {
            return false;
        };
        let Some((group, tags)) = self.names.get(registry) else {
            return false;
        };
        tags.get(tag)
            .is_some_and(|&index| self.contains(*group, index, id))
    }
}

static BUILT_IN: LazyLock<TagSet> = LazyLock::new(|| TagSet::compile(tags::TAG_GROUPS, 0));

/// 一个进程里最多装多少份（只有标签真的变了的重载才占一份）。
///
/// How many sets one process may install (only a reload that really changes tags takes
/// one).
const MAX_GENERATIONS: usize = 4096;

/// 装过的每一份，按代数放（第 `n` 代在 `n - 1`）。都泄漏成了 `&'static`，所以读不用锁。
///
/// Every installed set by generation (generation `n` at `n - 1`). All are leaked into
/// `&'static`, so reading takes no lock.
static INSTALLED: [OnceLock<&'static TagSet>; MAX_GENERATIONS] =
    [const { OnceLock::new() }; MAX_GENERATIONS];

/// 现在生效的是第几代；0 是内置的。
///
/// The generation in effect; 0 is the built-in set.
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

/// 装的时候串行。里面是装过的每一份的内容指纹，第 `n` 代在 `n - 1`。
///
/// Installs are serialized. This holds the content fingerprint of every installed set,
/// generation `n` at `n - 1`.
static INSTALL: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// 一张表的内容指纹，和注册表在表里的先后无关。
///
/// The content fingerprint of a table, independent of the order of its registries.
fn fingerprint(table: &TagTable) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    table.iter().fold(0_u64, |sum, group| {
        let mut hasher = DefaultHasher::new();
        group.hash(&mut hasher);
        sum.wrapping_add(hasher.finish())
    })
}

/// `set` 是不是就是 `table` 编译出来的那一份：注册表一样多、不重复，每个注册表的标签
/// 逐个同名、同条目、同顺序。
///
/// Whether `set` is what `table` compiles to: as many registries, none twice, and every
/// registry's tags equal one by one in name, entries and order.
fn same_content(set: &TagSet, table: &TagTable) -> bool {
    table.len() == set.groups.len()
        && table.iter().enumerate().all(|(index, (registry, tags))| {
            table[..index]
                .iter()
                .all(|(earlier, _)| earlier != registry)
                && set.group(registry).is_some_and(|group| {
                    group.tags.len() == tags.len()
                        && group
                            .tags
                            .iter()
                            .zip(tags)
                            .all(|(tag, (name, ids))| tag.name == name && tag.ids == ids)
                })
        })
}

/// 内置的标签（没有数据包时生效的那一份）。
///
/// The built-in tags (the set in effect without data packs).
pub fn built_in_tags() -> &'static TagSet {
    &BUILT_IN
}

/// 现在生效的标签。两次原子读，不加锁。
///
/// The tags in effect. Two atomic loads, no lock.
#[inline]
pub fn active_tags() -> &'static TagSet {
    match ACTIVE.load(Ordering::Acquire) {
        0 => &BUILT_IN,
        generation => INSTALLED
            .get(generation - 1)
            .and_then(OnceLock::get)
            .copied()
            .unwrap_or(&BUILT_IN),
    }
}

/// 一份要装进去的标签：注册表名 → 按顺序的（标签名，条目 ID）。必须包含那个注册表内置的
/// 全部标签并保持它们的顺序（内置标签的下标是编译进各处常量里的），新标签接在后面。
///
/// One set of tags to install: registry name → ordered (tag name, entry ids). It must
/// hold every built-in tag of that registry in its built-in order (built-in tag indexes
/// are compiled into constants everywhere), with new tags after them.
pub type TagTable = Vec<(String, Vec<(String, Vec<i32>)>)>;

/// 装一份标签并让它生效，返回它。表会被泄漏成 `&'static`。内置的组里缺了的标签、顺序不对
/// 的标签会让各处常量指错位置，所以这里先核对，不对就拒绝。
///
/// 内容和以前装过的某一份一样时不再装新的，直接让那一份重新生效：来回启用、停用同一组
/// 包只占用它们各自的一份，内存不随重载次数涨。
///
/// Install a set of tags and put it in effect, returning it. The table is leaked into
/// `&'static`. A missing or reordered built-in tag would make constants everywhere point
/// at the wrong tag, so this checks first and refuses a bad table.
///
/// A table whose content equals a set installed earlier installs nothing and puts that
/// set back in effect: enabling and disabling the same packs over and over takes one set
/// per distinct content, and memory does not grow with the number of reloads.
pub fn install_tags(table: TagTable) -> Result<&'static TagSet, String> {
    let mut installed = INSTALL.lock().unwrap_or_else(|error| error.into_inner());
    let print = fingerprint(&table);
    let earlier = installed
        .iter()
        .enumerate()
        .filter(|&(_, &candidate)| candidate == print)
        .filter_map(|(index, _)| INSTALLED.get(index)?.get().copied())
        .find(|set| same_content(set, &table));
    if let Some(set) = earlier {
        ACTIVE.store(set.generation as usize, Ordering::Release);
        return Ok(set);
    }
    let Some(slot) = INSTALLED.get(installed.len()) else {
        return Err(format!(
            "more than {MAX_GENERATIONS} tag generations in one run; restart the server"
        ));
    };
    let ordered = ordered_groups(table)?;
    let generation = installed.len() + 1;
    let set: &'static TagSet =
        Box::leak(Box::new(TagSet::compile(ordered.leak(), generation as u64)));
    let _ = slot.set(set);
    installed.push(print);
    ACTIVE.store(generation, Ordering::Release);
    Ok(set)
}

/// 这个进程装过多少份不同内容的标签。
///
/// How many sets of distinct content this process has installed.
pub fn installed_tag_sets() -> usize {
    INSTALL
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .len()
}

/// 核对一张表（内置标签都在原下标上）并按内置的组序排好、泄漏成 `&'static`。
///
/// Check a table (every built-in tag at its built-in index), order it by the built-in
/// groups and leak it into `&'static`.
fn ordered_groups(table: TagTable) -> Result<Vec<TagGroup>, String> {
    for built_in in tags::TAG_GROUPS {
        let (_, tags) = table
            .iter()
            .find(|(registry, _)| registry == built_in.registry)
            .ok_or_else(|| format!("the tag table lacks registry {}", built_in.registry))?;
        for (index, tag) in built_in.tags.iter().enumerate() {
            if tags.get(index).map(|(name, _)| name.as_str()) != Some(tag.name) {
                return Err(format!(
                    "tag {} of {} is not at its built-in index {index}",
                    tag.name, built_in.registry
                ));
            }
        }
    }
    let mut ordered: Vec<TagGroup> = Vec::with_capacity(table.len());
    let mut rest = table;
    // 内置的组保持内置的顺序和下标，别的组接在后面。
    // Built-in groups keep their built-in order and indexes; other groups follow.
    for built_in in tags::TAG_GROUPS {
        if let Some(at) = rest
            .iter()
            .position(|(registry, _)| registry == built_in.registry)
        {
            ordered.push(leak_group(rest.remove(at)));
        }
    }
    ordered.extend(rest.into_iter().map(leak_group));
    Ok(ordered)
}

thread_local! {
    /// 加载线程编译新一代函数时，命令解析看的那一份标签（见 [`with_pending_tags`]）。
    ///
    /// The tags the command parser reads while the loader thread compiles the next
    /// generation's functions (see [`with_pending_tags`]).
    static PENDING: std::cell::Cell<Option<&'static TagSet>> = const { std::cell::Cell::new(None) };
}

/// 在这个线程上把 `table`（`None` 是内置的标签）当成命令解析看的标签跑 `f`。官方先装好
/// 新一代标签再编译函数；Bamboo 的新一代在换代时才生效，所以加载线程编译函数时用这一份，
/// 函数里按标签解析的参数（`#标签` 方块 / 物品谓词、资源或标签参数）拿到的是新一代的条目。
/// 这份另外编译一次、泄漏掉，不占代数。
///
/// Run `f` on this thread with `table` (`None` for the built-in tags) as the tags the
/// command parser reads. The official server loads the new tags before it compiles
/// functions; in Bamboo the new generation takes effect only at the swap, so the loader
/// thread compiles functions against this set and tag arguments (`#tag` block / item
/// predicates, resource-or-tag arguments) get the new generation's entries. This set is
/// compiled separately and leaked, and takes no generation.
pub fn with_pending_tags<T>(table: Option<&TagTable>, f: impl FnOnce() -> T) -> T {
    let pending = match table {
        Some(table) => match ordered_groups(table.clone()) {
            Ok(ordered) => Box::leak(Box::new(TagSet::compile(ordered.leak(), u64::MAX))),
            Err(_) => active_tags(),
        },
        None => built_in_tags(),
    };
    let before = PENDING.with(|cell| cell.replace(Some(pending)));
    let result = f();
    PENDING.with(|cell| cell.set(before));
    result
}

/// 命令解析看的标签：加载线程编译函数时是 [`with_pending_tags`] 给的那一份，别的时候就是
/// [`active_tags`]。只有命令解析用它，游戏逻辑的热路径不多一次线程局部读。
///
/// The tags the command parser reads: the set from [`with_pending_tags`] while the loader
/// thread compiles functions, [`active_tags`] otherwise. Only the command parser uses it,
/// so hot game paths pay no thread-local read.
pub fn parse_tags() -> &'static TagSet {
    PENDING
        .with(std::cell::Cell::get)
        .unwrap_or_else(active_tags)
}

fn leak_group((registry, tags): (String, Vec<(String, Vec<i32>)>)) -> TagGroup {
    let tags: Vec<Tag> = tags
        .into_iter()
        .map(|(name, ids)| Tag {
            name: name.leak(),
            ids: ids.leak(),
        })
        .collect();
    TagGroup {
        registry: registry.leak(),
        tags: tags.leak(),
    }
}

/// 按标签算出来的一份缓存，跟着标签的代数走：每一代第一次用到时算一次，之后读它不加锁
/// （一次原子读拿代数，再一次 `OnceLock` 读）。和标签本身一样，算过的每一代都泄漏成
/// `&'static`（调用方拿着引用），只有真被读到的代才占内存。
///
/// A cache computed from tags that follows the tag generation: computed once per
/// generation on first use, read without a lock afterwards (one atomic load for the
/// generation, one `OnceLock` read). Like the tags themselves every computed generation
/// is leaked into `&'static` (callers hold references); only generations actually read
/// take memory.
pub struct TagCache<T: 'static> {
    built: [OnceLock<&'static T>; MAX_GENERATIONS + 1],
}

impl<T: Send + Sync + 'static> TagCache<T> {
    pub const fn new() -> Self {
        Self {
            built: [const { OnceLock::new() }; MAX_GENERATIONS + 1],
        }
    }

    /// 现在这一代标签下的值，没算过就用 `build` 算。
    ///
    /// The value under the tags in effect, computed with `build` if not yet.
    pub fn get(&self, build: impl FnOnce() -> T) -> &'static T {
        let generation = ACTIVE.load(Ordering::Acquire);
        self.built[generation.min(MAX_GENERATIONS)].get_or_init(|| Box::leak(Box::new(build())))
    }
}

impl<T: Send + Sync + 'static> Default for TagCache<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// 现在生效的标签是第几代（0 是内置的）。按名字缓存解析结果的地方拿它判断要不要清缓存。
///
/// The generation of the tags in effect (0 is the built-in set). Caches of parse results
/// by name compare it to decide whether to clear.
pub fn active_generation() -> u64 {
    ACTIVE.load(Ordering::Acquire) as u64
}

/// 内置标签整理成 [`install_tags`] 吃的表。
///
/// The built-in tags as a table [`install_tags`] accepts.
pub fn built_in_table() -> TagTable {
    tags::TAG_GROUPS
        .iter()
        .map(|group| {
            let tags = group
                .tags
                .iter()
                .map(|tag| (tag.name.to_owned(), tag.ids.to_vec()))
                .collect();
            (group.registry.to_owned(), tags)
        })
        .collect()
}

/// 给改进程里数据包状态（标签、战利品覆盖层、命令解析认得的谓词名）的测试用的锁：这些
/// 都是整个进程一份，并行的测试拿着它装、复位，才不会换掉别的测试刚装上的那一份。
///
/// A lock for tests that change process-wide data pack state (tags, the loot overlay,
/// the predicate names the command parser knows): each is one per process, and holding
/// this while installing and resetting keeps parallel tests from swapping out each
/// other's state.
pub fn tag_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|error| error.into_inner())
}

/// 回到内置的标签（数据包不再覆盖任何标签时）。
///
/// Go back to the built-in tags (when no data pack overrides a tag any more).
pub fn reset_tags() {
    ACTIVE.store(0, Ordering::Release);
}

pub use crate::generated::tag_sources::{BOOTSTRAP_TAGS, TAG_SOURCES};

/// 一个注册表的条目名（带命名空间）到注册表 ID。只认有内置标签的那些注册表
/// （[`TAG_SOURCES`] 里的），别的返回 `None`。数据包的标签文件按它把条目名解析成 ID。
///
/// Entry name (with namespace) → registry id for one registry. Only the registries with
/// built-in tags (those in [`TAG_SOURCES`]) are known; others give `None`. Data pack tag
/// files resolve their entry names to ids through this.
pub fn registry_entry_ids(registry: &str) -> Option<HashMap<String, i32>> {
    use crate::{blocks, items, poi, registries};
    let names: Vec<&'static str> = match registry {
        "minecraft:block" => blocks::BLOCKS.iter().map(|block| block.name).collect(),
        "minecraft:item" => items::ITEMS.iter().map(|item| item.name).collect(),
        "minecraft:fluid" => registries::fluid::NAMES.to_vec(),
        "minecraft:entity_type" => registries::entity_type::NAMES.to_vec(),
        "minecraft:game_event" => registries::game_event::NAMES.to_vec(),
        "minecraft:potion" => registries::potion::NAMES.to_vec(),
        "minecraft:point_of_interest_type" => poi::POI_TYPES.iter().map(|kind| kind.name).collect(),
        synced => registries::SYNCED_REGISTRIES
            .iter()
            .find(|candidate| candidate.name == synced)?
            .entries
            .to_vec(),
    };
    Some(
        names
            .into_iter()
            .enumerate()
            .map(|(id, name)| {
                let name = if name.contains(':') {
                    name.to_owned()
                } else {
                    format!("minecraft:{name}")
                };
                (name, id as i32)
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 内置的那一份和 `TAG_GROUPS` 逐项一致；未知的注册表、标签、负 ID 都是假。
    ///
    /// The built-in set matches `TAG_GROUPS` entry for entry; unknown registries, tags
    /// and negative ids are false.
    #[test]
    fn the_built_in_set_matches_the_generated_table() {
        let set = built_in_tags();
        assert_eq!(set.generation, 0);
        for (group_index, group) in tags::TAG_GROUPS.iter().enumerate() {
            assert_eq!(set.group(group.registry), Some(group));
            for (tag_index, tag) in group.tags.iter().enumerate() {
                assert_eq!(set.find(group.registry, tag.name), Some(tag));
                let highest = tag.ids.iter().copied().max().unwrap_or(0) + 2;
                for id in 0..highest {
                    let expected = tag.ids.contains(&id);
                    assert_eq!(set.contains(group_index, tag_index, id as usize), expected);
                    assert_eq!(set.in_tag(group.registry, tag.name, id), expected);
                }
            }
        }
        assert!(!set.in_tag("minecraft:nope", "minecraft:logs", 1));
        assert!(!set.in_tag("minecraft:block", "minecraft:nope", 1));
        assert!(!set.in_tag("minecraft:block", "minecraft:logs", -1));
    }

    /// 每个有内置标签的注册表都有名字表，而且标签里的每个 ID 都在表里。
    ///
    /// Every registry with built-in tags has a name table covering every id its tags use.
    #[test]
    fn every_tagged_registry_has_entry_names() {
        assert_eq!(TAG_SOURCES.len(), tags::TAG_GROUPS.len());
        for (group, sources) in tags::TAG_GROUPS.iter().zip(TAG_SOURCES) {
            assert_eq!(group.registry, sources.registry);
            let names = registry_entry_ids(group.registry)
                .unwrap_or_else(|| panic!("{} has no entry names", group.registry));
            for (tag, source) in group.tags.iter().zip(sources.tags) {
                assert_eq!(tag.name, source.name);
                assert!(tag.ids.iter().all(|&id| (id as usize) < names.len()));
            }
        }
    }

    /// 一张少了内置标签或者顺序不对的表会让各处常量指错标签：拒绝。
    ///
    /// A table missing a built-in tag or reordering them would make constants everywhere
    /// point at the wrong tag: refused.
    #[test]
    fn a_table_that_moves_built_in_tags_is_refused() {
        let _lock = tag_test_lock();
        let mut table: TagTable = tags::TAG_GROUPS
            .iter()
            .map(|group| {
                let tags = group
                    .tags
                    .iter()
                    .map(|tag| (tag.name.to_owned(), tag.ids.to_vec()))
                    .collect();
                (group.registry.to_owned(), tags)
            })
            .collect();
        table[1].1.swap(0, 1);
        assert!(install_tags(table.clone()).is_err());
        table[1].1.swap(0, 1);
        table.remove(0);
        assert!(install_tags(table).is_err());
        assert_eq!(active_tags().generation, 0);
    }

    /// 来回装两份内容不同的表：每种内容只占一份，装回去的是原来那一份，内存不随换代的
    /// 次数涨。
    ///
    /// Installing two tables of different content back and forth takes one set per
    /// content and puts the earlier set back, so memory does not grow with the number of
    /// swaps.
    #[test]
    fn reinstalling_the_same_content_reuses_the_installed_set() {
        let _lock = tag_test_lock();
        let mut first = built_in_table();
        first[0].1.push(("test:reuse_a".to_owned(), vec![1, 2, 3]));
        let mut second = built_in_table();
        second[0].1.push(("test:reuse_b".to_owned(), vec![4]));
        // 注册表的先后不算内容。
        // The order of the registries is not content.
        let mut reordered = first.clone();
        reordered.reverse();

        let a = install_tags(first.clone()).unwrap();
        let b = install_tags(second.clone()).unwrap();
        assert_ne!(a.generation, b.generation);
        let sets = installed_tag_sets();
        for _ in 0..200 {
            let again = install_tags(first.clone()).unwrap();
            assert!(std::ptr::eq(again, a));
            assert!(std::ptr::eq(active_tags(), a));
            assert!(std::ptr::eq(install_tags(second.clone()).unwrap(), b));
            assert!(std::ptr::eq(install_tags(reordered.clone()).unwrap(), a));
            reset_tags();
            assert_eq!(active_tags().generation, 0);
        }
        assert_eq!(installed_tag_sets(), sets);
        reset_tags();
    }
}
