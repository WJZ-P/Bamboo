//! 连接事件的有序分发。 / Ordered connection callbacks.

use super::{Context, HookTable, Lease, abi, runtime::network_reply};
use abi::{EventHeader, Status, Str};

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

impl Context for Reply<'_> {
    fn network_reply(&mut self, text: &str) -> Status {
        if !self.writable {
            return Status::REFUSED;
        }
        let written = self.value.as_deref().unwrap_or(self.shown);
        let Some(value) = (self.accept)(self.shown, written, text) else {
            return Status::INVALID;
        };
        self.value = Some(value);
        Status::OK
    }
}

impl HookTable {
    fn network_event(
        &self,
        kind: u16,
        lease: &Lease,
        value: &mut String,
        accept: Accept<'_>,
        mut invoke: impl FnMut(
            EventHeader,
            &str,
            Option<abi::NetworkReplyFn>,
            &crate::Registration,
        ) -> (Status, u16),
    ) -> bool {
        let mut flags = 0;
        for listener in self.listeners_for(kind) {
            if flags & abi::CANCELLED != 0 && listener.flags & abi::IGNORE_CANCELLED != 0 {
                continue;
            }
            let mut reply = Reply {
                shown: value,
                accept,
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
            if status == Status::OK && reply.writable {
                flags = next_flags & abi::CANCELLED;
                if let Some(edit) = reply.value {
                    *value = edit;
                }
            }
        }
        flags & abi::CANCELLED != 0
    }

    /// 已认证的连接在工作线程检查登录原因。 / Check an authenticated login on a worker.
    pub fn pre_login(
        &self,
        uuid: abi::Uuid,
        name: &str,
        address: &str,
        lease: &Lease,
    ) -> Option<String> {
        let mut reason = "Login denied".to_owned();
        self.network_event(
            abi::PRE_LOGIN,
            lease,
            &mut reason,
            &|_, _, reason| (reason.len() <= 8192).then(|| reason.to_owned()),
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
        )
        .then_some(reason)
    }

    /// 在连接的截止时间内修改展示字段；取消时返回空。 / Edit a listing or suppress its response.
    pub fn server_list(
        &self,
        mut listing: String,
        accept: Accept<'_>,
        lease: &Lease,
    ) -> Option<String> {
        let cancelled = self.network_event(
            abi::SERVER_LIST_PING,
            lease,
            &mut listing,
            accept,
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
