//! 连接事件的有序分发。 / Ordered connection callbacks.

use super::{Context, HookTable, Lease, abi, runtime::network_reply};
use abi::{EventHeader, Status, Str};

struct Reply {
    validate: fn(&str) -> bool,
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

impl Context for Reply {
    fn network_reply(&mut self, text: &str) -> Status {
        if !self.writable {
            return Status::REFUSED;
        }
        if !(self.validate)(text) {
            return Status::INVALID;
        }
        self.value = Some(text.to_owned());
        Status::OK
    }
}

impl HookTable {
    fn network_event(
        &self,
        kind: u16,
        lease: &Lease,
        value: &mut String,
        validate: fn(&str) -> bool,
        mut invoke: impl FnMut(
            EventHeader,
            &str,
            Option<abi::NetworkReplyFn>,
            &crate::Registration,
        ) -> (Status, u16),
    ) -> (bool, Option<(usize, Status)>) {
        let mut flags = 0;
        let mut unfinished = None;
        for listener in self.listeners_for(kind) {
            if flags & abi::CANCELLED != 0 && listener.flags & abi::IGNORE_CANCELLED != 0 {
                continue;
            }
            let mut reply = Reply {
                validate,
                value: None,
                writable: listener.priority != abi::MONITOR,
            };
            let mut next_flags = flags;
            let writer = reply
                .writable
                .then_some(network_reply as abi::NetworkReplyFn);
            let status = self.callback(
                listener.plugin,
                usize::from(kind),
                &mut reply,
                Some(lease),
                || {
                    let (status, result) = invoke(
                        EventHeader {
                            kind,
                            flags,
                            size: 0,
                        },
                        value,
                        writer,
                        listener,
                    );
                    next_flags = result;
                    status
                },
            );
            if !reply.writable {
                continue;
            }
            if status != Status::OK {
                unfinished.get_or_insert((listener.plugin, status));
                continue;
            }
            flags = next_flags & abi::CANCELLED;
            if let Some(edit) = reply.value {
                *value = edit;
            }
        }
        (flags & abi::CANCELLED != 0, unfinished)
    }

    /// 有没有能拒绝登录的监听器。只有观察者时，没查成也不拦人。
    /// Whether any listener can refuse a login. With observers only, nobody is held up by a
    /// check that did not finish.
    pub fn guards_logins(&self) -> bool {
        self.listeners_for(abi::PRE_LOGIN)
            .iter()
            .any(|listener| listener.priority != abi::MONITOR)
    }

    /// 已认证的连接在工作线程检查登录原因。 / Check an authenticated login on a worker.
    pub fn pre_login(
        &self,
        uuid: abi::Uuid,
        name: &str,
        address: &str,
        lease: &Lease,
    ) -> LoginCheck {
        let mut reason = "Login denied".to_owned();
        let (denied, unfinished) = self.network_event(
            abi::PRE_LOGIN,
            lease,
            &mut reason,
            |s| s.len() <= 8192,
            |mut header, reason, reply, l| {
                header.size = size_of::<abi::PreLogin>() as u32;
                let mut event = abi::PreLogin {
                    header,
                    uuid,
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
        );
        match unfinished {
            _ if denied => LoginCheck::Deny(reason),
            Some((plugin, status)) => LoginCheck::Unfinished {
                plugin: self.plugins()[plugin].id().to_owned(),
                status,
            },
            None => LoginCheck::Allow,
        }
    }

    /// 在连接的截止时间内修改展示字段；取消时返回空。 / Edit a listing or suppress its response.
    pub fn server_list(
        &self,
        mut listing: String,
        validate: fn(&str) -> bool,
        lease: &Lease,
    ) -> Option<String> {
        let (cancelled, _) = self.network_event(
            abi::SERVER_LIST_PING,
            lease,
            &mut listing,
            validate,
            |mut header, listing, reply, l| {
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
        (!cancelled).then_some(listing)
    }
}
