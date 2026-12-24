//! 能直接调的服务：谁发布了什么。调的时候不拿着锁，被调的插件可以再发布、再调别人。
//! Services called directly: who offers what. No lock is held during a call, so the plugin called
//! may itself publish services and call others.
use super::{Platform, Status};
use crate::{HookTable, Provided, abi, fail};
use std::{cell::RefCell, collections::BTreeMap, sync::RwLock};

/// 一个插件最多发布这么多。 / Most services one plugin may offer.
pub(crate) const OFFERS: usize = 32;
/// 一次回调里最多替插件留着这么多份没取走的答复。 / Answers kept per callback until fetched.
const KEPT: usize = 64;

/// 嵌在回调里的调用要用的。 / What a callback carries for the calls made from it.
pub(in crate::runtime) struct Nested {
    /// 最外层是 `on_disable`。 / The outermost callback is `on_disable`.
    pub(in crate::runtime) stopping: bool,
    /// 最外层是补全。 / The outermost callback is a suggestion.
    pub(in crate::runtime) suggesting: bool,
    /// 缓冲不够长、还没取走的答复。 / Answers whose buffer was too short, waiting to be fetched.
    kept: RefCell<Vec<Kept>>,
}

struct Kept {
    name: String,
    version: u32,
    request: String,
    answer: String,
}

impl Nested {
    pub(in crate::runtime) fn new(stopping: bool, suggesting: bool) -> Self {
        Self {
            stopping,
            suggesting,
            kept: RefCell::default(),
        }
    }

    /// 同样的参数再问一次，直接给上次那份，不再叫对方。装得下才算取走。
    /// The same question again gets the earlier answer without calling anyone. It is given up only
    /// once it fits.
    pub(in crate::runtime) fn fetch(
        &self,
        name: &str,
        version: u32,
        request: &str,
        capacity: usize,
    ) -> Option<String> {
        let mut kept = self.kept.borrow_mut();
        let index = kept.iter().position(|kept| {
            kept.version == version && kept.name == name && kept.request == request
        })?;
        Some(if kept[index].answer.len() <= capacity {
            kept.remove(index).answer
        } else {
            kept[index].answer.clone()
        })
    }

    pub(in crate::runtime) fn keep(&self, name: &str, version: u32, request: &str, answer: &str) {
        let mut kept = self.kept.borrow_mut();
        if kept.len() == KEPT {
            kept.remove(0);
        }
        kept.push(Kept {
            name: name.to_owned(),
            version,
            request: request.to_owned(),
            answer: answer.to_owned(),
        });
    }
}

pub(in crate::runtime) fn name_taken(name: &str) -> Status {
    fail!(REFUSED, "another plugin already provides {name}")
}
pub(in crate::runtime) fn too_many() -> Status {
    fail!(REFUSED, "this plugin already provides {OFFERS} services")
}

pub(super) struct Calls(RwLock<BTreeMap<String, Provided>>);

impl Platform {
    /// 装载时发布的直接带进来。 / Starts out with what was published while loading.
    pub(crate) fn new(offers: BTreeMap<String, Provided>) -> Self {
        Self {
            calls: Calls(RwLock::new(offers)),
            directory: Default::default(),
            currencies: Default::default(),
        }
    }

    /// 发布或者换掉自己的。别的插件还占着的名字 `REFUSED`，它停用了就可以接过来。
    /// Publish, or replace one's own. A name another plugin holds is `REFUSED` until it is disabled.
    pub(in crate::runtime) fn provide_call(
        &self,
        hooks: &HookTable,
        name: &str,
        offer: Provided,
    ) -> Result<(), Status> {
        let live = |plugin: usize| !hooks.plugins()[plugin].disabled();
        let mailbox = self
            .directory
            .lock()
            .map_err(|_| Status::UNAVAILABLE)?
            .services
            .get(name)
            .is_some_and(|&(owner, _)| owner != offer.plugin && live(owner));
        let mut calls = self.calls.0.write().map_err(|_| Status::UNAVAILABLE)?;
        let taken = calls
            .get(name)
            .is_some_and(|old| old.plugin != offer.plugin && live(old.plugin));
        let own = |(other, old): (&String, &Provided)| other != name && old.plugin == offer.plugin;
        if mailbox || taken {
            return Err(name_taken(name));
        }
        if calls.iter().filter(|&entry| own(entry)).count() >= OFFERS {
            return Err(too_many());
        }
        calls.insert(name.to_owned(), offer);
        Ok(())
    }

    /// 没人提供、提供者停用了 `NOT_FOUND`，还没启用完 `UNAVAILABLE`，版本不对 `TOO_OLD`。
    /// `NOT_FOUND` without a working provider, `UNAVAILABLE` before it is enabled, `TOO_OLD` for
    /// another version.
    pub(in crate::runtime) fn provider_of(
        &self,
        hooks: &HookTable,
        name: &str,
        version: u32,
    ) -> Result<Provided, Status> {
        let offer = self
            .offer(hooks, name)
            .ok_or_else(|| fail!(NOT_FOUND, "no plugin provides the service {name}"))?;
        if offer.version != version {
            return Err(fail!(
                TOO_OLD,
                "{name} is at version {}, not {version}",
                offer.version
            ));
        }
        let provider = &hooks.plugins()[offer.plugin];
        if !provider.running() {
            return Err(fail!(
                UNAVAILABLE,
                "{} is not enabled yet or has stopped",
                provider.id()
            ));
        }
        Ok(offer)
    }

    pub(super) fn offer(&self, hooks: &HookTable, name: &str) -> Option<Provided> {
        let offer = *self.calls.0.read().ok()?.get(name)?;
        (!hooks.plugins()[offer.plugin].disabled()).then_some(offer)
    }

    /// 撤掉自己发布的，返回有没有。 / Withdraw one's own offer; tells whether there was one.
    pub(super) fn withdraw_call(&self, plugin: usize, name: &str) -> bool {
        self.calls.0.write().is_ok_and(|mut calls| {
            let own = calls.get(name).is_some_and(|old| old.plugin == plugin);
            own && calls.remove(name).is_some()
        })
    }
}

/// 收对方的答复；给几次算最后一次。 / Receives the answer; the last one given counts.
pub(in crate::runtime) struct Reply {
    limit: usize,
    text: String,
}

impl Reply {
    pub(in crate::runtime) fn new(limit: usize) -> Self {
        Self {
            limit,
            text: String::new(),
        }
    }
    pub(in crate::runtime) fn into_text(self) -> String {
        self.text
    }
    pub(in crate::runtime) unsafe extern "C" fn answer(output: *mut u8, text: abi::Str) -> Status {
        let Some(reply) = (unsafe { output.cast::<Self>().as_mut() }) else {
            return Status::INVALID;
        };
        if text.len > reply.limit {
            return Status::INVALID;
        }
        let Some(text) = (unsafe { text.as_str() }) else {
            return Status::INVALID;
        };
        text.clone_into(&mut reply.text);
        Status::OK
    }
}
