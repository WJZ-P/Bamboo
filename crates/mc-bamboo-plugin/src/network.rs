//! 连接事件的有序分发。 / Ordered connection callbacks.

use super::{Context, HookTable, Lease, Registration, abi, runtime::network_reply};
use abi::{EventHeader, Status, Str};

crate::plain_context!(Reply<'_>);
/// 收下监听器的一次回复：它看到的内容、它已经写过的、这次写的。返回空表示不合格。
/// Accept one reply of a listener: what it was shown, what it already wrote and the new text.
/// `None` refuses it.
type Accept<'a> = &'a dyn Fn(&str, &str, &str) -> Option<String>;

struct Reply<'a> {
    shown: &'a str,
    accept: Accept<'a>,
    value: Option<String>,
    writable: bool,
}

/// 登录检查的结论。 / What a login check decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginCheck {
    /// 没有插件拦。 / No plugin objects.
    Allow,
    /// 插件拒绝，附上原因。 / Refused by a plugin, with its reason.
    Deny(String),
    /// 有个能拒绝人的监听器没查成：出错了，或者插件已经停用。放行等于绕过它。
    /// A listener able to refuse did not get to: it failed or its plugin is disabled. Letting
    /// the player in would bypass it.
    Unfinished {
        /// 哪个插件。 / Which plugin.
        plugin: String,
        /// 它的结果。 / What it answered.
        status: Status,
    },
}

impl Context for Reply<'_> {
    fn network_reply(&mut self, text: &str) -> Status {
        if !self.writable {
            return Status::REFUSED;
        }
        let written = self.value.as_deref().unwrap_or(self.shown);
        let Some(value) = (self.accept)(self.shown, written, text) else {
            return crate::fail!(
                INVALID,
                "the reply is too long or a field in it cannot be used"
            );
        };
        self.value = Some(value);
        Status::OK
    }
}

/// 调一个监听器：事件头、当前文本、写回的入口、监听器；交回它的结果和取消位。
/// Calls one listener with the header, the current text, the reply writer and the listener.
type Invoke<'a> =
    dyn FnMut(EventHeader, &str, Option<abi::NetworkReplyFn>, &Registration) -> (Status, u16) + 'a;

impl HookTable {
    /// 让一个监听器看一次；能写的那些改动记进 `flags` 和 `value`。
    /// Show the event to one listener; what a writable one changes lands in `flags` and `value`.
    fn network_listener(
        &self,
        listener: &Registration,
        lease: &Lease,
        flags: &mut u16,
        value: &mut String,
        accept: Accept<'_>,
        invoke: &mut Invoke<'_>,
    ) -> Status {
        if *flags & abi::CANCELLED != 0 && listener.flags & abi::IGNORE_CANCELLED != 0 {
            return Status::OK;
        }
        let mut reply = Reply {
            shown: value,
            accept,
            value: None,
            writable: listener.priority != abi::MONITOR,
        };
        let mut next_flags = *flags;
        let writer = reply
            .writable
            .then_some(network_reply as abi::NetworkReplyFn);
        let header = EventHeader {
            kind: listener.kind,
            flags: *flags,
            size: 0,
        };
        let status = self.callback(
            listener.plugin,
            usize::from(listener.kind),
            &mut reply,
            Some(lease),
            || {
                let (status, result) = invoke(header, value, writer, listener);
                next_flags = result;
                status
            },
        );
        if reply.writable && status == Status::OK {
            *flags = next_flags & abi::CANCELLED;
            if let Some(edit) = reply.value {
                *value = edit;
            }
        }
        status
    }

    /// 有没有能拒绝登录的监听器。只有观察者时，没查成也不拦人。
    /// Whether any listener can refuse a login. With observers only, nobody is held up by a
    /// check that did not finish.
    pub fn guards_logins(&self) -> bool {
        self.listeners_for(abi::PRE_LOGIN)
            .iter()
            .any(|listener| listener.priority != abi::MONITOR)
    }

    /// 已认证的连接在工作线程检查登录原因。只观察的监听器在有了结论以后各自去跑，这里不等。
    /// Check an authenticated login on a worker. Observers run by themselves once it is decided
    /// and are not waited for.
    pub fn pre_login(
        &self,
        uuid: abi::Uuid,
        name: &str,
        address: &str,
        lease: &Lease,
    ) -> LoginCheck {
        let mut login = Login {
            uuid,
            name: name.to_owned(),
            address: address.to_owned(),
            reason: "Login denied".to_owned(),
            flags: 0,
        };
        let mut unfinished = None;
        let listeners = self.listeners_for(abi::PRE_LOGIN);
        for listener in listeners {
            if listener.priority != abi::MONITOR {
                let status = login.show(self, listener, lease);
                if status != Status::OK {
                    unfinished.get_or_insert((listener.plugin, status));
                }
            }
        }
        let answer = match unfinished {
            _ if login.flags & abi::CANCELLED != 0 => LoginCheck::Deny(login.reason.clone()),
            Some((plugin, status)) => LoginCheck::Unfinished {
                plugin: self.plugins()[plugin].id().to_owned(),
                status,
            },
            None => LoginCheck::Allow,
        };
        if lease.revoked() {
            // 连接已经按没查成处理了，这里的结论不算数。
            // The connection gave up on this check, so what it decided never happened.
            return answer;
        }
        if answer != LoginCheck::Allow {
            login.flags |= abi::CANCELLED;
        }
        let mut observers: Vec<_> = listeners
            .iter()
            .filter(|listener| listener.priority == abi::MONITOR)
            .map(|listener| listener.plugin)
            .collect();
        observers.dedup();
        for plugin in observers {
            let (hooks, mut login) = (self.clone(), login.clone());
            let submitted = self.submit_observer(plugin, move || {
                for listener in hooks.listeners_for(abi::PRE_LOGIN) {
                    if listener.priority == abi::MONITOR && listener.plugin == plugin {
                        login.show(&hooks, listener, &Lease::default());
                    }
                }
            });
            if submitted == Err(Status::REFUSED) {
                self.observers_behind(plugin);
            }
        }
        answer
    }

    /// 在连接的截止时间内修改展示字段；取消时返回空。 / Edit a listing or suppress its response.
    pub fn server_list(
        &self,
        mut listing: String,
        accept: Accept<'_>,
        lease: &Lease,
    ) -> Option<String> {
        let mut flags = 0;
        for listener in self.listeners_for(abi::SERVER_LIST_PING) {
            self.network_listener(
                listener,
                lease,
                &mut flags,
                &mut listing,
                accept,
                &mut |mut header, listing, reply, l| {
                    header.size = size_of::<abi::ServerListPing>() as u32;
                    let mut event = abi::ServerListPing {
                        header,
                        listing: Str::borrowed(listing),
                        reply,
                    };
                    (
                        unsafe { (l.call)(&raw mut event.header, l.user) },
                        event.header.flags,
                    )
                },
            );
        }
        (flags & abi::CANCELLED == 0).then_some(listing)
    }
}

/// 一次登录，逐个给监听器看。 / One login as it is shown to listener after listener.
#[derive(Clone)]
struct Login {
    uuid: abi::Uuid,
    name: String,
    address: String,
    reason: String,
    flags: u16,
}

impl Login {
    fn show(&mut self, hooks: &HookTable, listener: &Registration, lease: &Lease) -> Status {
        let Self {
            uuid,
            name,
            address,
            reason,
            flags,
        } = self;
        hooks.network_listener(
            listener,
            lease,
            flags,
            reason,
            &|_, _, reason| (reason.len() <= 8192).then(|| reason.to_owned()),
            &mut |mut header, reason, reply, l| {
                header.size = size_of::<abi::PreLogin>() as u32;
                let mut event = abi::PreLogin {
                    header,
                    uuid: *uuid,
                    name: Str::borrowed(name),
                    address: Str::borrowed(address),
                    reason: Str::borrowed(reason),
                    reply,
                };
                (
                    unsafe { (l.call)(&raw mut event.header, l.user) },
                    event.header.flags,
                )
            },
        )
    }
}
