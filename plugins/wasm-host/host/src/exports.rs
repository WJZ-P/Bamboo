//! 组件的导出：装载时按名字查一次，没有的留空。缺哪个就只是用不了哪个，所以旧契约编的组件和
//! 只写了几个导出的组件都装得上。
//!
//! A component's exports, looked up by name once at load with missing ones left empty. A missing
//! export only takes its own feature away, so components built from older contracts and those
//! with just a few exports both load.
use crate::{convert, wit, wit::bamboo::plugin::types::PermissionSubject as OldSubject};
use wasmtime::{
    Error, Result, Store,
    component::{
        Component, ComponentExportIndex, ComponentNamedList, ComponentType, Func, Instance, Lift,
        Lower, TypedFunc,
    },
};

/// 事件以外的导出。 / Exports other than events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Entry {
    Manifest,
    Load,
    Enable,
    Disable,
    SaveDevState,
    RestoreDevState,
    PermissionCheck,
    Command,
    ParsedCommand,
    Suggestion,
    Task,
    Retired,
    IslandsMerged,
    ServiceCall,
    Chunk,
}

const ENTRIES: [(Entry, &str); 15] = [
    (Entry::Manifest, "manifest"),
    (Entry::Load, "load"),
    (Entry::Enable, "enable"),
    (Entry::Disable, "disable"),
    (Entry::SaveDevState, "save-dev-state"),
    (Entry::RestoreDevState, "restore-dev-state"),
    (Entry::PermissionCheck, "permission-check"),
    (Entry::Command, "on-command"),
    (Entry::ParsedCommand, "on-parsed-command"),
    (Entry::Suggestion, "on-suggestion"),
    (Entry::Task, "on-task"),
    (Entry::Retired, "on-retired"),
    (Entry::IslandsMerged, "on-islands-merged"),
    (Entry::ServiceCall, "on-service-call"),
    (Entry::Chunk, "on-chunk"),
];

impl Entry {
    /// 导出的名字。 / The export's name.
    pub(crate) fn name(self) -> &'static str {
        ENTRIES[self as usize].1
    }
}

/// 导出收哪一种记录，真的是 1.3 的。 / Which record an export takes; true for the one of 1.3.
pub(crate) struct Forms {
    /// 下标是事件编号。 / Indexed by event number.
    events: Box<[bool]>,
    permission: bool,
}

/// 一个组件有哪些导出，所有实例共用。 / The exports a component has, shared by its instances.
pub(crate) struct Index {
    entries: [Option<ComponentExportIndex>; ENTRIES.len()],
    /// 下标是事件编号。 / Indexed by event number.
    events: Box<[Option<ComponentExportIndex>]>,
}

/// 契约里这个事件的导出叫什么；契约里没有的事件返回 `None`。
/// The export of this event, `None` for events outside the contract.
pub(crate) fn event_name(kind: u16) -> Option<&'static str> {
    convert::EVENTS
        .iter()
        .find(|(number, _)| *number == kind)
        .map(|(_, name)| *name)
}

impl Index {
    pub(crate) fn new(component: &Component) -> std::result::Result<Self, String> {
        let find = |name: &str| component.get_export_index(None, name);
        let entries = ENTRIES.map(|(_, name)| find(name));
        for needed in [Entry::Manifest, Entry::Load] {
            if entries[needed as usize].is_none() {
                return Err(format!("the component does not export `{}`", needed.name()));
            }
        }
        let count = convert::EVENTS.last().map_or(0, |(kind, _)| kind + 1);
        let mut events = vec![None; count.into()];
        for &(kind, name) in convert::EVENTS {
            events[usize::from(kind)] = find(name);
        }
        Ok(Self {
            entries,
            events: events.into(),
        })
    }

    #[cfg(test)]
    pub(crate) fn empty() -> Self {
        Self {
            entries: [None; ENTRIES.len()],
            events: Box::default(),
        }
    }

    /// 有没有这个导出。 / Whether this export exists.
    pub(crate) fn has(&self, entry: Entry) -> bool {
        self.entries[entry as usize].is_some()
    }

    /// 有没有这个事件的导出。 / Whether the export of this event exists.
    pub(crate) fn hears(&self, kind: u16) -> bool {
        self.events
            .get(usize::from(kind))
            .is_some_and(Option::is_some)
    }
}

/// 一个实例的导出，签名都核对过。 / One instance's exports, signatures already checked.
pub(crate) struct Exports {
    entries: [Option<Func>; ENTRIES.len()],
    events: Box<[Option<Func>]>,
    forms: std::sync::Arc<Forms>,
}

/// 核对一个事件导出收的是不是 `E`。 / Check that an event export takes `E`.
pub(crate) fn typed<E: ComponentType + Lower + 'static, T>(
    func: &Func,
    store: &Store<T>,
) -> Result<bool> {
    func.typed::<(E, u16, u64), (i32,)>(store).map(|_| false)
}

/// 核对一个事件导出收的是现在的记录还是旧的；是旧的返回 `true`。
/// Check whether an event export takes the current record or the old one, `true` for the old.
pub(crate) fn either<E, Old, T>(func: &Func, store: &Store<T>) -> Result<bool>
where
    E: ComponentType + Lower + 'static,
    Old: ComponentType + Lower + 'static,
{
    match typed::<E, T>(func, store) {
        Ok(_) => Ok(false),
        Err(current) => func
            .typed::<(Old, u16, u64), (i32,)>(store)
            .map(|_| true)
            .map_err(|_| current),
    }
}

impl Exports {
    /// 取一个实例的导出。第一个实例没有 `forms`，要核对全部签名；同一个组件后来的实例类型一样，
    /// 直接用它的。
    ///
    /// Take one instance's exports. The first instance has no `forms` and gets every signature
    /// checked; later ones of the same component have the same types and reuse the result.
    pub(crate) fn new<T: 'static>(
        index: &Index,
        instance: &Instance,
        store: &mut Store<T>,
        forms: Option<std::sync::Arc<Forms>>,
    ) -> std::result::Result<Self, String> {
        let mut find = |at: &Option<ComponentExportIndex>| {
            at.as_ref()
                .and_then(|at| instance.get_func(&mut *store, at))
        };
        let entries = std::array::from_fn(|at| find(&index.entries[at]));
        let events: Box<[Option<Func>]> = index.events.iter().map(find).collect();
        let forms = match forms {
            Some(forms) => forms,
            None => std::sync::Arc::new(check(&entries, &events, store)?),
        };
        Ok(Self {
            entries,
            events,
            forms,
        })
    }

    /// 签名核对的结果，给后来的实例用。 / The checked forms, for later instances.
    pub(crate) fn forms(&self) -> std::sync::Arc<Forms> {
        self.forms.clone()
    }

    /// 这个事件的导出收的是 1.3 的记录。 / This event's export takes the record of 1.3.
    pub(crate) fn old(&self, kind: u16) -> bool {
        self.forms.events[usize::from(kind)]
    }

    /// 调一个事件的导出。登记时已经确认有它。 / Call an event's export, known to exist since registration.
    pub(crate) fn event<T: 'static, E: ComponentType + Lower>(
        &self,
        store: &mut Store<T>,
        kind: u16,
        event: &E,
        flags: u16,
        user: u64,
    ) -> Result<i32> {
        let func = self.events[usize::from(kind)].ok_or_else(missing)?;
        // `check` 核对过这个签名。 / `check` verified this signature.
        let func = unsafe { TypedFunc::<(&E, u16, u64), (i32,)>::new_unchecked(func) };
        func.call(store, (event, flags, user))
            .map(|(result,)| result)
    }

    /// 没有这个导出时返回 `None`。 / `None` without this export.
    fn run<T: 'static, P, R>(
        &self,
        store: &mut Store<T>,
        entry: Entry,
        params: P,
    ) -> Result<Option<R>>
    where
        P: ComponentNamedList + Lower,
        R: ComponentType + Lift + Send + Sync + 'static,
    {
        let Some(func) = self.entries[entry as usize] else {
            return Ok(None);
        };
        // `check` 核对过这个签名。 / `check` verified this signature.
        let func = unsafe { TypedFunc::<P, (R,)>::new_unchecked(func) };
        func.call(store, params).map(|(result,)| Some(result))
    }

    pub(crate) fn call_manifest<T: 'static>(&self, store: &mut Store<T>) -> Result<String> {
        self.run(store, Entry::Manifest, ())?.ok_or_else(missing)
    }
    pub(crate) fn call_load<T: 'static>(&self, store: &mut Store<T>, config: &str) -> Result<i32> {
        self.run(store, Entry::Load, (config,))?.ok_or_else(missing)
    }
    pub(crate) fn call_enable<T: 'static>(&self, store: &mut Store<T>) -> Result<i32> {
        Ok(self.run(store, Entry::Enable, ())?.unwrap_or(0))
    }
    pub(crate) fn call_disable<T: 'static>(&self, store: &mut Store<T>) -> Result<i32> {
        Ok(self.run(store, Entry::Disable, ())?.unwrap_or(0))
    }
    pub(crate) fn call_save_dev_state<T: 'static>(&self, store: &mut Store<T>) -> Result<Vec<u8>> {
        Ok(self
            .run(store, Entry::SaveDevState, ())?
            .unwrap_or_default())
    }
    pub(crate) fn call_restore_dev_state<T: 'static>(
        &self,
        store: &mut Store<T>,
        data: &[u8],
    ) -> Result<i32> {
        Ok(self
            .run(store, Entry::RestoreDevState, (data,))?
            .unwrap_or(0))
    }
    pub(crate) fn call_permission_check<T: 'static>(
        &self,
        store: &mut Store<T>,
        subject: wit::PermissionSubjectV2,
        node: &str,
        user: u64,
    ) -> Result<i32> {
        let entry = Entry::PermissionCheck;
        if self.forms.permission {
            let subject = OldSubject {
                player: subject.player,
                uuid: subject.uuid,
                name: subject.name,
                level: subject.level,
            };
            self.run(store, entry, (&subject, node, user))?
        } else {
            self.run(store, entry, (&subject, node, user))?
        }
        .ok_or_else(missing)
    }
    pub(crate) fn call_on_command<T: 'static>(
        &self,
        store: &mut Store<T>,
        sender: u64,
        arguments: &str,
        user: u64,
    ) -> Result<i32> {
        self.run(store, Entry::Command, (sender, arguments, user))?
            .ok_or_else(missing)
    }
    pub(crate) fn call_on_parsed_command<T: 'static>(
        &self,
        store: &mut Store<T>,
        sender: u64,
        arguments: &[wit::CommandArgument],
        user: u64,
    ) -> Result<i32> {
        self.run(store, Entry::ParsedCommand, (sender, arguments, user))?
            .ok_or_else(missing)
    }
    pub(crate) fn call_on_suggestion<T: 'static>(
        &self,
        store: &mut Store<T>,
        request: &wit::SuggestionRequest,
        user: u64,
    ) -> Result<i32> {
        self.run(store, Entry::Suggestion, (request, user))?
            .ok_or_else(missing)
    }
    pub(crate) fn call_on_task<T: 'static>(
        &self,
        store: &mut Store<T>,
        player: u64,
        user: u64,
    ) -> Result<i32> {
        self.run(store, Entry::Task, (player, user))?
            .ok_or_else(missing)
    }
    pub(crate) fn call_on_retired<T: 'static>(
        &self,
        store: &mut Store<T>,
        user: u64,
    ) -> Result<i32> {
        Ok(self.run(store, Entry::Retired, (user,))?.unwrap_or(0))
    }
    pub(crate) fn call_on_chunk<T: 'static>(
        &self,
        store: &mut Store<T>,
        chunk: Option<wit::ChunkCopy>,
        user: u64,
    ) -> Result<i32> {
        self.run(store, Entry::Chunk, (chunk, user))?
            .ok_or_else(missing)
    }
    pub(crate) fn call_on_islands_merged<T: 'static>(
        &self,
        store: &mut Store<T>,
        slot: u64,
        kept: &str,
        dropped: &str,
        user: u64,
    ) -> Result<std::result::Result<String, i32>> {
        self.run(store, Entry::IslandsMerged, (slot, kept, dropped, user))?
            .ok_or_else(missing)
    }
    pub(crate) fn call_on_service_call<T: 'static>(
        &self,
        store: &mut Store<T>,
        caller: &str,
        request: &str,
        user: u64,
    ) -> Result<std::result::Result<String, i32>> {
        self.run(store, Entry::ServiceCall, (caller, request, user))?
            .ok_or_else(missing)
    }
}

/// 登记时已经查过有没有，走到这里是宿主自己的错。
/// Registration already looked, so getting here is a fault of the host.
fn missing() -> Error {
    Error::msg("the component lacks this export")
}

fn check<T>(
    entries: &[Option<Func>; ENTRIES.len()],
    events: &[Option<Func>],
    store: &Store<T>,
) -> std::result::Result<Forms, String> {
    fn is<P, R, T>(func: &Func, store: &Store<T>) -> Result<()>
    where
        P: ComponentNamedList + Lower,
        R: ComponentType + Lift + 'static,
    {
        func.typed::<P, (R,)>(store).map(drop)
    }
    type Answer = std::result::Result<String, i32>;
    let wrong = |name: &str, error: Error| {
        format!("export `{name}` does not match the component contract: {error:#}")
    };
    let mut permission = false;
    for (entry, name) in ENTRIES {
        let Some(func) = &entries[entry as usize] else {
            continue;
        };
        match entry {
            Entry::Manifest => is::<(), String, T>(func, store),
            Entry::Load => is::<(String,), i32, T>(func, store),
            Entry::Enable | Entry::Disable => is::<(), i32, T>(func, store),
            Entry::SaveDevState => is::<(), Vec<u8>, T>(func, store),
            Entry::RestoreDevState => is::<(Vec<u8>,), i32, T>(func, store),
            Entry::PermissionCheck => is::<(wit::PermissionSubjectV2, String, u64), i32, T>(
                func, store,
            )
            .or_else(|current| {
                permission = is::<(OldSubject, String, u64), i32, T>(func, store).is_ok();
                if permission { Ok(()) } else { Err(current) }
            }),
            Entry::Command => is::<(u64, String, u64), i32, T>(func, store),
            Entry::ParsedCommand => {
                is::<(u64, Vec<wit::CommandArgument>, u64), i32, T>(func, store)
            }
            Entry::Suggestion => is::<(wit::SuggestionRequest, u64), i32, T>(func, store),
            Entry::Task => is::<(u64, u64), i32, T>(func, store),
            Entry::Retired => is::<(u64,), i32, T>(func, store),
            Entry::IslandsMerged => is::<(u64, String, String, u64), Answer, T>(func, store),
            Entry::ServiceCall => is::<(String, String, u64), Answer, T>(func, store),
            Entry::Chunk => is::<(Option<wit::ChunkCopy>, u64), i32, T>(func, store),
        }
        .map_err(|error| wrong(name, error))?;
    }
    let mut forms = vec![false; events.len()].into_boxed_slice();
    for &(kind, name) in convert::EVENTS {
        if let Some(func) = &events[usize::from(kind)] {
            forms[usize::from(kind)] =
                convert::form(kind, func, store).map_err(|error| wrong(name, error))?;
        }
    }
    Ok(Forms {
        events: forms,
        permission,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_are_listed_in_the_order_of_their_numbers() {
        for (at, (entry, _)) in ENTRIES.iter().enumerate() {
            assert_eq!(*entry as usize, at);
        }
        assert_eq!(event_name(0), Some("on-player-join"));
        assert_eq!(event_name(u16::MAX), None);
        assert!(convert::EVENTS.is_sorted_by_key(|(kind, _)| *kind));
    }
}
