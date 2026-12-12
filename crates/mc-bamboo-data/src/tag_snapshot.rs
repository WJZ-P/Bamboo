//! 世界当前可按名访问的标签绑定。
//! The named tags bound in one world.

use std::{cell::RefCell, collections::BTreeMap, sync::Arc};

use crate::{
    Tag,
    tag_set::{SetTag, TagTable, built_in_tags},
    tags::TAG_GROUPS,
};

/// 一个注册表中有定义的标签，包括有名的空标签。
/// Named tags in one registry, including bound empty tags.
pub type Bindings = BTreeMap<String, Vec<i32>>;

/// 只在服务端使用，成员用结构键表示，不加入同步帧。
/// Server-only structure tags store keys and never enter the network groups.
pub type StructureTags = BTreeMap<String, Vec<String>>;

/// 未改变的组借用内置表，重新绑定的组随世界代回收。
/// Unchanged groups borrow the core table. Rebound groups live with their generation.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TagSnapshot {
    /// 未覆盖时用内置结构标签。
    /// Use core structure tags when absent.
    pub structures: Option<Arc<StructureTags>>,
    changed: BTreeMap<&'static str, Arc<Bindings>>,
}

/// 读一个世界的注册表标签。
/// A registry's visible tags in one world.
#[derive(Clone, Copy)]
pub enum Group<'a> {
    Core(&'static [Tag]),
    Bound(&'a Bindings),
    /// 没有命令所属世界的上下文时，当前线程绑定的那一份里的一组。
    /// A group of the set bound to this thread, when no command world context is installed.
    Set(&'a [SetTag]),
}

impl Group<'_> {
    /// 在某注册表里逐个访问有名的标签。
    /// Visit the named tags in a registry.
    pub fn for_each(self, mut visit: impl FnMut(&str, &[i32])) {
        match self {
            Self::Core(tags) => tags.iter().for_each(|tag| visit(tag.name, tag.ids)),
            Self::Bound(tags) => tags.iter().for_each(|(name, ids)| visit(name, ids)),
            Self::Set(tags) => tags.iter().for_each(|tag| visit(&tag.name, &tag.ids)),
        }
    }

    /// 可发给客户端的标签数。
    /// The number of tags visible to clients.
    pub fn len(self) -> usize {
        match self {
            Self::Core(tags) => tags.len(),
            Self::Bound(tags) => tags.len(),
            Self::Set(tags) => tags.len(),
        }
    }

    /// 没有命名标签的组不参与网络同步。
    /// Groups without named tags are omitted from the network.
    pub fn is_empty(self) -> bool {
        self.len() == 0
    }
}

impl TagSnapshot {
    /// 与内置表共享相同内容的组。
    /// Share groups that agree with the core bindings.
    pub fn bind(&mut self, registry: &'static str, bindings: Bindings) {
        let core = core_group(registry);
        if bindings.len() == core.len()
            && core.iter().all(|tag| {
                bindings
                    .get(tag.name)
                    .is_some_and(|ids| ids.as_slice() == tag.ids)
            })
        {
            self.changed.remove(registry);
        } else {
            self.changed.insert(registry, Arc::new(bindings));
        }
    }

    /// 当此表没有 pending tags 时保留上次绑定。
    /// Retain the previous bindings when this registry has no pending tags.
    pub fn retain_group(&mut self, registry: &'static str, previous: &Self) {
        if let Some(group) = previous.changed.get(registry) {
            self.changed.insert(registry, Arc::clone(group));
        }
    }

    /// 按名字读取成员；名字被删除时返回 None。
    /// Read members by name. A removed name has no binding.
    pub fn find(&self, registry: &str, name: &str) -> Option<&[i32]> {
        if let Some(tags) = self.changed.get(registry) {
            return tags.get(name).map(Vec::as_slice);
        }
        built_in_tags().find(registry, name).map(|tag| &tag.ids[..])
    }

    /// 此注册表是否沿用内置绑定。
    /// Whether this registry uses its core bindings.
    pub fn core_group(&self, registry: &str) -> bool {
        !self.changed.contains_key(registry)
    }

    /// 读注册表中实际存在的标签。
    /// Read the tags actually present in a registry.
    pub fn group(&self, registry: &str) -> Group<'_> {
        self.changed.get(registry).map_or_else(
            || Group::Core(core_group(registry)),
            |group| Group::Bound(group),
        )
    }

    /// 配置和游戏阶段同步相同的注册表集合。
    /// The registry groups sent in both configuration and play.
    pub fn network_groups(&self) -> impl Iterator<Item = (&'static str, Group<'_>)> {
        TAG_GROUPS
            .iter()
            .map(|g| g.registry)
            .chain(
                self.changed
                    .keys()
                    .copied()
                    .filter(|key| built_in_tags().group(key).is_none()),
            )
            .map(|key| (key, self.group(key)))
            .filter(|(_, group)| !group.is_empty())
    }

    /// 旧读者按编译时槽位取值。缺失的内置名字在此投影中占一个空槽。
    /// Older readers use compiled slots. Missing core names occupy empty slots in this projection.
    pub fn numeric_slots(&self) -> Option<TagTable> {
        if self.changed.is_empty() && self.structures.is_none() {
            return None;
        }
        let mut table = crate::tag_set::built_in_table();
        for (registry, entries) in &mut table {
            if let Some(group) = self.changed.get(registry.as_str()) {
                for (name, ids) in &mut *entries {
                    ids.clear();
                    if let Some(values) = group.get(name) {
                        ids.extend_from_slice(values);
                    }
                }
                entries.extend(
                    group
                        .iter()
                        .filter(|(name, _)| built_in_tags().find(registry, name).is_none())
                        .map(|(name, ids)| (name.clone(), ids.clone())),
                );
            }
        }
        Some(table)
    }

    /// 只在命令解析和补全期间安装世界查找上下文。
    /// Scope command parsing and suggestions to this world's bindings.
    pub fn with_parser<T>(self: &Arc<Self>, f: impl FnOnce() -> T) -> T {
        struct Restore(Option<Arc<TagSnapshot>>);
        impl Drop for Restore {
            fn drop(&mut self) {
                PARSER.set(self.0.take());
            }
        }
        let _restore = Restore(PARSER.replace(Some(Arc::clone(self))));
        f()
    }
}

/// 一个注册表内置的那一组标签。
/// The built-in tags of one registry.
fn core_group(registry: &str) -> &'static [Tag] {
    TAG_GROUPS
        .iter()
        .find(|group| group.registry == registry)
        .map_or(&[], |group| group.tags)
}

thread_local! {
    static PARSER: RefCell<Option<Arc<TagSnapshot>>> = const { RefCell::new(None) };
}

/// 结构补全使用解析所在世界的名字，包含显式为空的标签。
/// Complete structure names from the parsing world, including explicitly empty tags.
pub fn for_each_structure_tag(mut visit: impl FnMut(&str)) {
    let bound = PARSER.with_borrow(|snapshot| match snapshot {
        Some(snapshot) => snapshot.structures.clone(),
        None => crate::active_tags().structures.clone(),
    });
    if let Some(tags) = bound {
        for name in tags.keys() {
            visit(name);
        }
    } else {
        for (name, _) in crate::structure_map_tags::STRUCTURE_TAGS {
            visit(name);
        }
    }
}

/// 读本次命令所属世界的标签。单独嵌入命令解析器的调用者沿用原标签接口。
/// Look up tags for this command. Standalone parsers retain their existing tag context.
pub fn parser_group<T>(registry: &str, read: impl FnOnce(Group<'_>) -> T) -> T {
    PARSER.with_borrow(|snapshot| match snapshot {
        Some(snapshot) => read(snapshot.group(registry)),
        None => read(Group::Set(
            crate::active_tags()
                .group(registry)
                .map_or(&[], |g| &g.tags[..]),
        )),
    })
}

/// 按命令所属世界解析单个标签。
/// Resolve a named tag for this command.
pub fn parser_tag<T>(registry: &str, name: &str, read: impl FnOnce(Option<&[i32]>) -> T) -> T {
    PARSER.with_borrow(|snapshot| match snapshot {
        Some(snapshot) => read(snapshot.find(registry, name)),
        None => {
            let tags = crate::active_tags();
            read(tags.find(registry, name).map(|tag| &tag.ids[..]))
        }
    })
}
