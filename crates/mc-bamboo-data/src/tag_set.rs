//! 一份标签：内置的（生成器导出的 [`tags::TAG_GROUPS`]），或者数据包覆盖以后重算的一份。
//!
//! 标签查询遍布各个 crate，手里没有上下文可传。每一代数据拥有自己的一份 [`TagSet`]
//! （`Arc`，没有包动标签时是进程共用的内置那一份），干活的线程在入口把当前世界的那一代
//! 绑到线程上（见 [`crate::world_data`]），查询读线程局部的指针：一次线程局部读加两次
//! 下标和一次位测试；进程里没有包编译出来的标签集时连线程局部也不读（`EVERYONE`）。
//! 一代数据不再有人拿着时，它的标签集随它一起释放。
//!
//! One set of tags: the built-in one (the generator's [`tags::TAG_GROUPS`]) or a set
//! rebuilt after data packs override them.
//!
//! Tag lookups are spread over every crate with no context to pass along. Each data
//! generation owns its [`TagSet`] (an `Arc`; the built-in one shared by the process when
//! no pack touches a tag), and every working thread binds the generation of its world at
//! its entry (see [`crate::world_data`]). A lookup reads the thread-local pointer: one
//! thread-local read, two indexes and one bit test; while no set compiled from packs is
//! alive in the process it skips even the thread-local (`EVERYONE`). A generation nobody
//! holds any more frees its tag set with it.

use std::{
    any::Any,
    collections::HashMap,
    ptr,
    sync::{
        Arc, LazyLock, Mutex, OnceLock, PoisonError,
        atomic::{AtomicPtr, AtomicU64, Ordering},
    },
};

use crate::tags;

/// 进程里没有任何一份包编译出来的标签集活着时指着内置的那一份，否则是空指针。没有那样的
/// 标签集，每条线程绑着的就只可能是内置的那一份，查询不用再读线程局部：无包的服务器每次
/// 查询只多一次读。只有 [`COMPILED_ALIVE`] 的锁里面改它。
///
/// Points at the built-in set while no set compiled from packs is alive in the process,
/// and is null otherwise. Without such a set every thread can only be bound to the built-in
/// one, so a lookup need not read the thread-local at all: a server without tag packs pays
/// one load per lookup. Only written under the lock of [`COMPILED_ALIVE`].
static EVERYONE: AtomicPtr<TagSet> = AtomicPtr::new(ptr::null_mut());

/// 活着的、包编译出来的标签集有几份（内置的不算）。
///
/// How many sets compiled from packs are alive (the built-in one does not count).
static COMPILED_ALIVE: Mutex<usize> = Mutex::new(0);

/// 每条线程读到的都是它时返回内置的那一份，否则是空指针（要读线程自己的绑定）。
///
/// The built-in set when that is what every thread reads, null otherwise (the thread's own
/// binding decides).
#[inline]
pub(crate) fn everyone() -> *const TagSet {
    EVERYONE.load(Ordering::Acquire)
}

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

/// 一份标签集里的一个标签和它包含的条目 ID。
///
/// One tag of a set and the entry ids it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetTag {
    pub name: String,
    pub ids: Vec<i32>,
}

/// 一份标签集里一个注册表下的所有标签。
///
/// Every tag of one registry in a set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetGroup {
    pub registry: String,
    pub tags: Vec<SetTag>,
}

/// 按一份标签集算出来、跟着它一起释放的缓存，每种一个槽（[`TagSet::derived`]）。
///
/// Caches computed from one tag set and freed with it, one slot per kind
/// ([`TagSet::derived`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DerivedSlot {
    /// 附魔台和铁砧用的附魔定义表。
    ///
    /// The enchantment definitions the enchanting table and the anvil use.
    EnchantmentDefinitions,
}

const DERIVED_SLOTS: usize = 1;

// 只按名字查找，发包和遍历始终按 groups 的顺序。
// Lookup only. Iteration and packet order always come from groups.
type NameIndex<T> = HashMap<String, T, foldhash::fast::RandomState>;

/// 一份标签：和 [`tags::TAG_GROUPS`] 同样形状的表（内置的组和标签下标不变，数据包新加的
/// 标签接在各组后面），外加每个标签一份按条目 ID 编号的位集。内容归它自己所有。
///
/// One set of tags: a table shaped like [`tags::TAG_GROUPS`] (built-in groups and tag
/// indexes unchanged, tags added by data packs appended to their group) plus one bitset
/// over entry ids per tag. It owns its content.
pub struct TagSet {
    /// 各注册表的标签，内置的组在内置的下标上。
    ///
    /// The tags of every registry, built-in groups at their built-in indexes.
    pub groups: Vec<SetGroup>,
    pub(crate) structures: Option<Arc<crate::tag_snapshot::StructureTags>>,
    /// 和 `groups` 对齐：`bits[组][标签]`。
    ///
    /// Parallel to `groups`: `bits[group][tag]`.
    bits: Vec<Vec<Box<[u64]>>>,
    /// 注册表名 → （组下标，标签名 → 标签下标）。
    ///
    /// Registry name → (group index, tag name → tag index).
    names: NameIndex<(usize, NameIndex<usize>)>,
    /// 进程里每编译一份加一；内置的是 0。按标签算过东西、又不归这份标签所有的缓存拿它
    /// 当键。
    ///
    /// Incremented with every set compiled in the process; the built-in one is 0. Caches
    /// derived from tags but not owned by the set key on it.
    pub id: u64,
    derived: [OnceLock<Box<dyn Any + Send + Sync>>; DERIVED_SLOTS],
}

impl Drop for TagSet {
    fn drop(&mut self) {
        if self.id == 0 {
            return;
        }
        // 先取内置的那一份：它第一次初始化时自己要拿下面这把锁。
        // The built-in set first: its first initialisation takes the lock below itself.
        let built_in = Arc::as_ptr(Self::built_in()).cast_mut();
        let mut alive = COMPILED_ALIVE
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *alive -= 1;
        if *alive == 0 {
            // 最后一份包编译的标签集没了：没有线程还绑着它（绑着就拿着它的 `Arc`）。
            // The last compiled set is gone, and no thread is still bound to one (a binding
            // holds its `Arc`).
            EVERYONE.store(built_in, Ordering::Release);
        }
    }
}

impl std::fmt::Debug for TagSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TagSet").field("id", &self.id).finish()
    }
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
    fn compile(groups: Vec<SetGroup>, id: u64) -> Self {
        let bits = groups
            .iter()
            .map(|group| group.tags.iter().map(|tag| bitset(&tag.ids)).collect())
            .collect();
        let names = groups
            .iter()
            .enumerate()
            .map(|(index, group)| {
                let tags = group
                    .tags
                    .iter()
                    .enumerate()
                    .map(|(tag_index, tag)| (tag.name.clone(), tag_index))
                    .collect();
                (group.registry.clone(), (index, tags))
            })
            .collect();
        Self {
            groups,
            structures: None,
            bits,
            names,
            id,
            derived: [const { OnceLock::new() }; DERIVED_SLOTS],
        }
    }

    /// 内置的标签（没有数据包动标签时每个世界用的那一份），整个进程共用。
    ///
    /// The built-in tags (the set every world uses when no data pack touches a tag),
    /// shared by the whole process.
    pub fn built_in() -> &'static Arc<TagSet> {
        static BUILT_IN: LazyLock<Arc<TagSet>> = LazyLock::new(|| {
            let groups = tags::TAG_GROUPS
                .iter()
                .map(|group| SetGroup {
                    registry: group.registry.to_owned(),
                    tags: group
                        .tags
                        .iter()
                        .map(|tag| SetTag {
                            name: tag.name.to_owned(),
                            ids: tag.ids.to_vec(),
                        })
                        .collect(),
                })
                .collect();
            let built_in = Arc::new(TagSet::compile(groups, 0));
            let alive = COMPILED_ALIVE
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if *alive == 0 {
                EVERYONE.store(Arc::as_ptr(&built_in).cast_mut(), Ordering::Release);
            }
            drop(alive);
            built_in
        });
        &BUILT_IN
    }

    /// 把一张表编译成一份标签集。内置的组里缺了的标签、顺序不对的标签会让各处常量指错
    /// 位置，所以这里先核对，不对就拒绝。
    ///
    /// Compile a table into a tag set. A missing or reordered built-in tag would make
    /// constants everywhere point at the wrong tag, so this checks first and refuses a
    /// bad table.
    pub fn from_table(table: TagTable) -> Result<Self, String> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let groups = ordered_groups(table)?;
        let set = Self::compile(groups, NEXT.fetch_add(1, Ordering::Relaxed));
        // 从这一刻起可能有线程绑着内置以外的一份，查询改读线程自己的绑定。这一份还没交给
        // 任何线程，所以先于每一次绑定。
        // From here on a thread may be bound to something other than the built-in set, so
        // lookups go by each thread's own binding. Nobody has this set yet, so the switch
        // precedes every binding of it.
        *COMPILED_ALIVE
            .lock()
            .unwrap_or_else(PoisonError::into_inner) += 1;
        EVERYONE.store(ptr::null_mut(), Ordering::Release);
        Ok(set)
    }

    /// 与数字标签共用同一代结构标签。
    /// Bind structure tags for the same generation as the numeric tags.
    pub fn with_structures(mut self, snapshot: &crate::tag_snapshot::TagSnapshot) -> Self {
        self.structures = snapshot.structures.clone();
        self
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
    pub fn find(&self, registry: &str, tag: &str) -> Option<&SetTag> {
        let (group, tags) = self.names.get(registry)?;
        self.groups[*group].tags.get(*tags.get(tag)?)
    }

    /// 按注册表名和标签名查一个标签的（组下标，标签下标），给 [`Self::contains`] 用。
    /// 热路径可以按这份标签的 [`Self::id`] 记住它，省掉每次按名字的两次查表。
    ///
    /// The (group index, tag index) of a tag by registry and tag name, for
    /// [`Self::contains`]. Hot paths may keep it keyed by this set's [`Self::id`] and
    /// skip the two lookups by name.
    pub fn index_of(&self, registry: &str, tag: &str) -> Option<(usize, usize)> {
        let (group, tags) = self.names.get(registry)?;
        Some((*group, *tags.get(tag)?))
    }

    /// 一个注册表的那一组；没有标签的注册表是 `None`。
    ///
    /// The group of one registry; `None` for a registry without tags.
    pub fn group(&self, registry: &str) -> Option<&SetGroup> {
        let (group, _) = self.names.get(registry)?;
        self.groups.get(*group)
    }

    /// 一个标签的条目 ID；注册表或标签不存在时是空表。
    ///
    /// The entry ids of one tag; empty when the registry or the tag is absent.
    pub fn ids(&self, registry: &str, tag: &str) -> &[i32] {
        self.find(registry, tag).map_or(&[], |tag| &tag.ids)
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

    /// 按这份标签算出来的一份缓存：第一次用到时用 `build` 算，之后读它是一次 `OnceLock`
    /// 读加一次类型核对。缓存归这份标签所有，随它一起释放。一个槽只放一种类型。
    ///
    /// A cache computed from this set: built with `build` on first use, read afterwards
    /// with one `OnceLock` read and one type check. The set owns the cache and frees it
    /// with itself. One slot holds one type.
    pub fn derived<T: Any + Send + Sync>(
        &self,
        slot: DerivedSlot,
        build: impl FnOnce(&TagSet) -> T,
    ) -> &T {
        self.derived[slot as usize]
            .get_or_init(|| Box::new(build(self)))
            .downcast_ref()
            .expect("one derived slot holds one type")
    }
}

/// 一份要编译的标签：注册表名 → 按顺序的（标签名，条目 ID）。必须包含那个注册表内置的
/// 全部标签并保持它们的顺序（内置标签的下标是编译进各处常量里的），新标签接在后面。
///
/// One set of tags to compile: registry name → ordered (tag name, entry ids). It must
/// hold every built-in tag of that registry in its built-in order (built-in tag indexes
/// are compiled into constants everywhere), with new tags after them.
pub type TagTable = Vec<(String, Vec<(String, Vec<i32>)>)>;

/// 核对一张表（内置标签都在原下标上）并按内置的组序排好。
///
/// Check a table (every built-in tag at its built-in index) and order it by the built-in
/// groups.
fn ordered_groups(table: TagTable) -> Result<Vec<SetGroup>, String> {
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
    let mut ordered: Vec<SetGroup> = Vec::with_capacity(table.len());
    let mut rest = table;
    // 内置的组保持内置的顺序和下标，别的组接在后面。
    // Built-in groups keep their built-in order and indexes; other groups follow.
    for built_in in tags::TAG_GROUPS {
        if let Some(at) = rest
            .iter()
            .position(|(registry, _)| registry == built_in.registry)
        {
            ordered.push(owned_group(rest.remove(at)));
        }
    }
    ordered.extend(rest.into_iter().map(owned_group));
    Ok(ordered)
}

fn owned_group((registry, tags): (String, Vec<(String, Vec<i32>)>)) -> SetGroup {
    SetGroup {
        registry,
        tags: tags
            .into_iter()
            .map(|(name, ids)| SetTag { name, ids })
            .collect(),
    }
}

/// 内置的标签。
///
/// The built-in tags.
pub fn built_in_tags() -> &'static TagSet {
    TagSet::built_in()
}

/// 内置标签整理成 [`TagSet::from_table`] 吃的表。
///
/// The built-in tags as a table [`TagSet::from_table`] accepts.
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
        assert_eq!(set.id, 0);
        for (group_index, group) in tags::TAG_GROUPS.iter().enumerate() {
            let owned = set.group(group.registry).expect("内置的组都在");
            assert_eq!(owned.registry, group.registry);
            assert_eq!(owned.tags.len(), group.tags.len());
            for (tag_index, tag) in group.tags.iter().enumerate() {
                let found = set.find(group.registry, tag.name).expect("内置的标签都在");
                assert_eq!(found, &owned.tags[tag_index]);
                assert_eq!(found.name, tag.name);
                assert_eq!(found.ids, tag.ids);
                assert_eq!(set.ids(group.registry, tag.name), tag.ids);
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
        assert!(set.ids("minecraft:nope", "minecraft:logs").is_empty());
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
        let mut table = built_in_table();
        table[1].1.swap(0, 1);
        assert!(TagSet::from_table(table.clone()).is_err());
        table[1].1.swap(0, 1);
        table.remove(0);
        assert!(TagSet::from_table(table).is_err());
    }

    /// 编译出来的每一份都有自己的编号，内容归它自己：新加的标签查得到，注册表在表里的
    /// 先后不影响内置的下标。
    ///
    /// Every compiled set has its own id and owns its content: an added tag is found, and
    /// the order of the registries in the table does not move built-in indexes.
    #[test]
    fn a_compiled_table_owns_its_content() {
        let mut table = built_in_table();
        table[0].1.push(("test:added".to_owned(), vec![1, 2, 3]));
        table.reverse();
        let first = TagSet::from_table(table.clone()).unwrap();
        let second = TagSet::from_table(table).unwrap();
        assert_ne!(first.id, 0);
        assert_ne!(first.id, second.id);
        let registry = tags::TAG_GROUPS[0].registry;
        assert_eq!(first.ids(registry, "test:added"), [1, 2, 3]);
        assert!(first.in_tag(registry, "test:added", 2));
        assert!(!built_in_tags().in_tag(registry, "test:added", 2));
        for (index, group) in tags::TAG_GROUPS.iter().enumerate() {
            assert_eq!(first.groups[index].registry, group.registry);
        }
    }

    /// 按标签算出来的缓存每份标签只算一次，各份各算各的。
    ///
    /// A derived cache is built once per set, and each set builds its own.
    #[test]
    fn derived_caches_are_built_once_per_set() {
        let first = TagSet::from_table(built_in_table()).unwrap();
        let second = TagSet::from_table(built_in_table()).unwrap();
        let mut builds = 0;
        for _ in 0..3 {
            let value: &u64 = first.derived(DerivedSlot::EnchantmentDefinitions, |set| {
                builds += 1;
                set.id
            });
            assert_eq!(*value, first.id);
        }
        let value: &u64 = second.derived(DerivedSlot::EnchantmentDefinitions, |set| set.id);
        assert_eq!(*value, second.id);
        assert_eq!(builds, 1);
    }
}
