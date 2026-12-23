//! 连接事件的有序分发。 / Ordered connection callbacks.

use super::{Context, HookTable, Lease, abi, runtime::network_reply};
use abi::{EventHeader, Status, Str};
use mc_bamboo_nbt::{Tag, json::tag_to_json};
use mc_bamboo_protocol::{components::text::checked_component, text::Component};

/// 登录检查或服务器列表这一次监听的改动。 / What one listener of a network event changes.
struct Reply {
    validate: fn(&str) -> bool,
    value: Option<String>,
    writable: bool,
    /// 能用组件写原因的登录事件；`PreLogin` 的原因是纯文本，213 的是 JSON。
    /// A login event, which takes a component as its reason: plain text for `PreLogin`, JSON for 213.
    login: Option<Reason>,
    /// `deny_login_json` 写的组件。 / The component written by `deny_login_json`.
    json: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Reason {
    Text,
    Json,
}

/// 组件的字面文字，翻译键照写。给还只认纯文本原因的监听器看。
/// The literal text of a component, translation keys as they are, for listeners that only know
/// plain text reasons.
fn literal(tag: &Tag, out: &mut String) {
    match tag {
        Tag::String(text) => out.push_str(text),
        Tag::List(parts) => parts.iter().for_each(|part| literal(part, out)),
        Tag::Compound(fields) => {
            for key in ["text", "translate", "extra"] {
                if let Some((_, value)) = fields.iter().find(|(name, _)| name == key) {
                    literal(value, out);
                }
            }
        }
        _ => {}
    }
}

impl crate::ServerContext for Reply {
    fn deny_login_json(&mut self, reason: Component) -> Result<(), Status> {
        let Some(kind) = self.login else {
            return Err(Status::NO_CONTEXT);
        };
        if !self.writable {
            return Err(Status::REFUSED);
        }
        let json = tag_to_json(reason.tag()).to_string();
        self.value = Some(if kind == Reason::Json {
            json.clone()
        } else {
            let mut text = String::new();
            literal(reason.tag(), &mut text);
            text
        });
        self.json = Some(json);
        Ok(())
    }
}

impl crate::PlayersContext for Reply {}
impl crate::EntitiesContext for Reply {}
impl crate::StacksContext for Reply {}
impl crate::BlocksContext for Reply {}
impl crate::RegionsContext for Reply {}

impl Context for Reply {
    fn network_reply(&mut self, text: &str) -> Status {
        if !self.writable {
            return Status::REFUSED;
        }
        if !(self.validate)(text) {
            return Status::INVALID;
        }
        self.value = Some(text.to_owned());
        self.json = None;
        Status::OK
    }
}

impl HookTable {
    #[allow(clippy::too_many_arguments)]
    fn network_event(
        &self,
        kind: u16,
        lease: &Lease,
        mut flags: u16,
        value: &mut String,
        (login, json): (Option<Reason>, &mut Option<String>),
        validate: fn(&str) -> bool,
        mut invoke: impl FnMut(
            EventHeader,
            &str,
            Option<abi::NetworkReplyFn>,
            &crate::Registration,
        ) -> (Status, u16),
    ) -> bool {
        for listener in self.listeners_for(kind) {
            if flags & abi::CANCELLED != 0 && listener.flags & abi::IGNORE_CANCELLED != 0 {
                continue;
            }
            let mut reply = Reply {
                validate,
                value: None,
                writable: listener.priority != abi::MONITOR,
                login,
                json: None,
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
                if reply.json.is_some() {
                    flags = abi::CANCELLED;
                }
                if let Some(edit) = reply.value {
                    *value = edit;
                    *json = reply.json;
                }
            }
        }
        flags & abi::CANCELLED != 0
    }

    /// 已认证的连接在工作线程检查登录；拒绝时给出 JSON 组件写的原因。
    /// Check an authenticated login on a worker; a refusal comes with its reason as a JSON component.
    pub fn pre_login(
        &self,
        uuid: abi::Uuid,
        name: &str,
        address: &str,
        lease: &Lease,
    ) -> Option<String> {
        let mut reason = "Login denied".to_owned();
        let mut json = None;
        let denied = self.network_event(
            abi::PRE_LOGIN,
            lease,
            0,
            &mut reason,
            (Some(Reason::Text), &mut json),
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
        denied.then(|| json.unwrap_or_else(|| serde_json::json!({ "text": reason }).to_string()))
    }

    /// 原版的封禁、白名单、满员检查有了结论以后再问一遍。`refusal` 是原版的拒绝原因，JSON 组件；
    /// 返回最后的拒绝原因，空是放行。监听器出错时保留它之前的结论。
    ///
    /// Ask again once the vanilla ban, whitelist and player limit checks are done. `refusal` is the
    /// vanilla reason as a JSON component; the answer is the final one, or none to let the player
    /// in. A failing listener leaves the verdict as it was.
    pub fn login_verdict(
        &self,
        uuid: abi::Uuid,
        name: &str,
        address: &str,
        verdict: u32,
        refusal: Option<String>,
        lease: &Lease,
    ) -> Option<String> {
        let flags = if refusal.is_some() { abi::CANCELLED } else { 0 };
        let mut reason = refusal.unwrap_or_else(|| r#"{"text":"Login denied"}"#.to_owned());
        self.network_event(
            abi::LOGIN_VERDICT,
            lease,
            flags,
            &mut reason,
            (Some(Reason::Json), &mut None),
            |text| {
                let value = serde_json::from_str(text).ok();
                value.is_some_and(|value| {
                    checked_component(&mc_bamboo_nbt::json::json_to_tag(&value)).is_some()
                })
            },
            |mut header, reason, reply, l| {
                header.size = size_of::<abi::LoginVerdict>() as u32;
                let mut event = abi::LoginVerdict {
                    header,
                    uuid,
                    name: Str::borrowed(name),
                    address: Str::borrowed(address),
                    verdict,
                    reserved: 0,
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
            0,
            &mut listing,
            (None, &mut None),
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
