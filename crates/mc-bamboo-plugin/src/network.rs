//! 连接事件的有序分发。 / Ordered connection callbacks.

use super::{Context, HookTable, Lease, Registration, abi, runtime::network_reply};
use abi::{EventHeader, Status, Str};
use mc_bamboo_nbt::{Tag, json::tag_to_json};
use mc_bamboo_protocol::{components::text::checked_component, text::Component};

/// 收下监听器的一次回复：它看到的内容、它已经写过的、这次写的。返回空表示不合格。
/// Accept one reply of a listener: what it was shown, what it already wrote and the new text.
/// `None` refuses it.
type Accept<'a> = &'a dyn Fn(&str, &str, &str) -> Option<String>;

/// 登录检查或服务器列表这一次监听的改动。 / What one listener of a network event changes.
struct Reply<'a> {
    shown: &'a str,
    accept: Accept<'a>,
    value: Option<String>,
    writable: bool,
    /// 能用组件写原因的登录事件。 / A login event, which takes a component as its reason.
    login: Option<Reason>,
    /// `deny_login_json` 写的组件。 / The component written by `deny_login_json`.
    json: Option<String>,
}

/// 监听器看到的原因怎么写：`PreLogin` 是纯文本，213 是 JSON 组件。
/// How listeners see the reason: plain text for `PreLogin`, a JSON component for 213.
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

/// 登录检查的结论。 / What a login check decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginCheck {
    /// 没有插件拦。 / No plugin objects.
    Allow,
    /// 不放行，附上 JSON 组件写的原因。 / Refused, with the reason as a JSON component.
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

impl crate::PlayersContext for Reply<'_> {}
impl crate::EntitiesContext for Reply<'_> {}
impl crate::StacksContext for Reply<'_> {}
impl crate::BlocksContext for Reply<'_> {}
impl crate::RegionsContext for Reply<'_> {}
impl crate::ServerContext for Reply<'_> {
    fn deny_login_json(&mut self, reason: Component) -> Result<(), Status> {
        let Some(kind) = self.login else {
            return Err(Status::NO_CONTEXT);
        };
        if !self.writable {
            return Err(crate::fail!(REFUSED, "an observer cannot deny a login"));
        }
        let json = tag_to_json(reason.tag()).to_string();
        self.value = Some(match kind {
            Reason::Json => json.clone(),
            Reason::Text => {
                let mut text = String::new();
                literal(reason.tag(), &mut text);
                text
            }
        });
        self.json = Some(json);
        Ok(())
    }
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
        self.json = None;
        Status::OK
    }
}

/// 调一个监听器：事件头、当前文本、写回的入口、监听器；交回它的结果和取消位。
/// Calls one listener with the header, the current text, the reply writer and the listener.
type Invoke<'a> =
    dyn FnMut(EventHeader, &str, Option<abi::NetworkReplyFn>, &Registration) -> (Status, u16) + 'a;

/// 监听器能改的那段文字。 / The text listeners may change.
struct Draft<'a> {
    value: &'a mut String,
    accept: Accept<'a>,
    /// 登录的原因才有：怎么写给监听器看，和它的组件原文。
    /// For login reasons only: how listeners see it, and the component it came from.
    login: Option<(Reason, &'a mut Option<String>)>,
}

impl HookTable {
    /// 让一个监听器看一次；能写的那些改动记进 `flags` 和 `value`。
    /// Show the event to one listener; what a writable one changes lands in `flags` and `value`.
    fn network_listener(
        &self,
        listener: &Registration,
        lease: &Lease,
        flags: &mut u16,
        draft: Draft<'_>,
        invoke: &mut Invoke<'_>,
    ) -> Status {
        if *flags & abi::CANCELLED != 0 && listener.flags & abi::IGNORE_CANCELLED != 0 {
            return Status::OK;
        }
        let Draft {
            value,
            accept,
            login,
        } = draft;
        let mut reply = Reply {
            shown: value,
            accept,
            value: None,
            writable: listener.priority != abi::MONITOR,
            login: login.as_ref().map(|(kind, _)| *kind),
            json: None,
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
            if reply.json.is_some() {
                *flags = abi::CANCELLED;
            }
            let written = reply.json;
            if let Some(edit) = reply.value {
                *value = edit;
                if let Some((_, json)) = login {
                    *json = written;
                }
            }
        }
        status
    }

    /// 这种登录事件（`PreLogin`、`LoginVerdict`）有没有能改结论的监听器。只有观察者时，没查成
    /// 也不拦人。
    /// Whether any listener of this login event, `PreLogin` or `LoginVerdict`, can change the
    /// outcome. With observers only, nobody is held up by a check that did not finish.
    pub fn guards_logins(&self, kind: u16) -> bool {
        self.listeners_for(kind)
            .iter()
            .any(|listener| listener.priority != abi::MONITOR)
    }

    /// 已认证的连接在工作线程检查登录。只观察的监听器在有了结论以后各自去跑，这里不等。
    /// Check an authenticated login on a worker. Observers run by themselves once it is decided
    /// and are not waited for.
    pub fn pre_login(
        &self,
        uuid: abi::Uuid,
        name: &str,
        address: &str,
        lease: &Lease,
    ) -> LoginCheck {
        let login = Login {
            kind: abi::PRE_LOGIN,
            verdict: abi::VERDICT_ALLOWED,
            uuid,
            name: name.to_owned(),
            address: address.to_owned(),
            reason: "Login denied".to_owned(),
            json: None,
            flags: 0,
        };
        self.decide_login(login, lease)
    }

    /// 原版的封禁、白名单、满员检查有了结论以后再问一遍。`refusal` 是原版的拒绝原因，JSON 组件；
    /// 取消位先按它置好。和 [`Self::pre_login`] 一样，没查成就不放行。
    ///
    /// Ask again once the vanilla ban, whitelist and player limit checks are done. `refusal` is the
    /// vanilla reason as a JSON component and sets the initial cancellation. As with
    /// [`Self::pre_login`], a check that did not finish lets nobody in.
    pub fn login_verdict(
        &self,
        uuid: abi::Uuid,
        name: &str,
        address: &str,
        verdict: u32,
        refusal: Option<String>,
        lease: &Lease,
    ) -> LoginCheck {
        let login = Login {
            kind: abi::LOGIN_VERDICT,
            verdict,
            uuid,
            name: name.to_owned(),
            address: address.to_owned(),
            flags: if refusal.is_some() { abi::CANCELLED } else { 0 },
            reason: refusal.unwrap_or_else(|| r#"{"text":"Login denied"}"#.to_owned()),
            json: None,
        };
        self.decide_login(login, lease)
    }

    fn decide_login(&self, mut login: Login, lease: &Lease) -> LoginCheck {
        let mut unfinished = None;
        let listeners = self.listeners_for(login.kind);
        for listener in listeners {
            if listener.priority != abi::MONITOR {
                let status = login.show(self, listener, lease);
                if status != Status::OK {
                    unfinished.get_or_insert((listener.plugin, status));
                }
            }
        }
        let answer = match unfinished {
            _ if login.flags & abi::CANCELLED != 0 => LoginCheck::Deny(login.refusal()),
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
            let kind = login.kind;
            let submitted = self.submit_observer(plugin, move || {
                for listener in hooks.listeners_for(kind) {
                    if listener.priority == abi::MONITOR && listener.plugin == plugin {
                        login.show(&hooks, listener, &Lease::default());
                    }
                }
            });
            if submitted == Err(Status::REFUSED) {
                self.observers_behind(plugin, kind);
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
                Draft {
                    value: &mut listing,
                    accept,
                    login: None,
                },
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
    kind: u16,
    verdict: u32,
    uuid: abi::Uuid,
    name: String,
    address: String,
    /// `PreLogin` 是纯文本，213 是 JSON 组件。 / Plain text for `PreLogin`, a JSON component for 213.
    reason: String,
    /// `reason` 的组件原文。 / The component `reason` came from.
    json: Option<String>,
    flags: u16,
}

/// 组件的长度和官方网络上限一样，由入口把关；纯文本沿用原来的上限。
/// Components are bounded by the vanilla network limit at the entry; plain text keeps its limit.
fn plain(_: &str, _: &str, reason: &str) -> Option<String> {
    (reason.len() <= 8192).then(|| reason.to_owned())
}
fn component(_: &str, _: &str, reason: &str) -> Option<String> {
    let value = serde_json::from_str(reason).ok()?;
    checked_component(&mc_bamboo_nbt::json::json_to_tag(&value)).map(|_| reason.to_owned())
}

impl Login {
    /// 断开时给玩家看的组件。 / The component shown on disconnection.
    fn refusal(&self) -> String {
        match (&self.json, self.kind) {
            (Some(json), _) => json.clone(),
            (None, abi::LOGIN_VERDICT) => self.reason.clone(),
            (None, _) => serde_json::json!({ "text": self.reason }).to_string(),
        }
    }

    fn show(&mut self, hooks: &HookTable, listener: &Registration, lease: &Lease) -> Status {
        let Self {
            kind,
            verdict,
            uuid,
            name,
            address,
            reason,
            json,
            flags,
        } = self;
        let (kind, verdict, uuid) = (*kind, *verdict, *uuid);
        let (name, address) = (Str::borrowed(name), Str::borrowed(address));
        let (form, accept): (_, Accept<'_>) = if kind == abi::LOGIN_VERDICT {
            (Reason::Json, &component)
        } else {
            (Reason::Text, &plain)
        };
        let draft = Draft {
            value: reason,
            accept,
            login: Some((form, json)),
        };
        hooks.network_listener(
            listener,
            lease,
            flags,
            draft,
            &mut |mut header, reason, reply, l| {
                let reason = Str::borrowed(reason);
                if kind == abi::LOGIN_VERDICT {
                    header.size = size_of::<abi::LoginVerdict>() as u32;
                    let mut event = abi::LoginVerdict {
                        header,
                        uuid,
                        name,
                        address,
                        verdict,
                        reserved: 0,
                        reason,
                        reply,
                    };
                    let status = unsafe { (l.call)(&raw mut event.header, l.user) };
                    return (status, event.header.flags);
                }
                header.size = size_of::<abi::PreLogin>() as u32;
                let mut event = abi::PreLogin {
                    header,
                    uuid,
                    name,
                    address,
                    reason,
                    reply,
                };
                let status = unsafe { (l.call)(&raw mut event.header, l.user) };
                (status, event.header.flags)
            },
        )
    }
}
