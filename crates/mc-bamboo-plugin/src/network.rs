//! 连接事件的有序分发。 / Ordered connection callbacks.

use super::{Context, HookTable, Lease, abi, runtime::network_reply};
use abi::{EventHeader, Status, Str};

crate::plain_context!(Reply);
struct Reply {
    validate: fn(&str) -> bool,
    value: Option<String>,
    writable: bool,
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
    ) -> bool {
        let mut flags = 0;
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
        )
        .then_some(reason)
    }

    /// 在连接的截止时间内修改展示字段；取消时返回空。 / Edit a listing or suppress its response.
    pub fn server_list(
        &self,
        mut listing: String,
        validate: fn(&str) -> bool,
        lease: &Lease,
    ) -> Option<String> {
        let cancelled = self.network_event(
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
