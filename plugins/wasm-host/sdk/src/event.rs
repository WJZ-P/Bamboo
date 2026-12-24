//! 事件数据和取消位。 / Event data and the cancelled flag.
use crate::{Adapter, CANCELLED, Plugin, bindings};

macro_rules! owner {
    (player, $event:ident) => {
        $event.player
    };
    (none, $event:ident) => {{
        let _ = $event;
        0
    }};
}

macro_rules! events {
    ($($number:literal, $constant:ident, $name:ident, $guest:ident, $owner:ident, $record:ident;)*) => {
        /// 事件编号，登记监听器时使用。 / Event numbers used to register listeners.
        pub mod kind {
            $(
                #[doc = concat!("`", stringify!($name), "`")]
                pub const $constant: u16 = $number;
            )*
        }

        /// 一个事件的内容，字段和 C ABI 的同名记录一致。
        /// One event's payload; fields match the C ABI record of the same name.
        #[derive(Clone, Debug, PartialEq)]
        #[non_exhaustive]
        pub enum EventData {
            $(
                #[doc = concat!("事件 ", stringify!($number), "。 / Event ", stringify!($number), ".")]
                $name(bindings::$record),
            )*
        }

        impl EventData {
            /// 事件编号。 / The event number.
            pub fn kind(&self) -> u16 {
                match self {
                    $(Self::$name(_) => $number,)*
                }
            }
            /// 事件里的玩家句柄，没有玩家字段时为零。
            /// The event's player handle, zero without a player field.
            pub fn player(&self) -> u64 {
                match self {
                    $(Self::$name(event) => owner!($owner, event),)*
                }
            }
        }

        impl<P: Plugin> bindings::Guest for Adapter<P> {
            fn permission_check(subject:bindings::PermissionSubjectV2,node:String,user:u64)->i32{
                Self::permission(&subject,&node,user)
            }
            fn save_dev_state()->Vec<u8>{ Self::save_state() }
            fn restore_dev_state(data:Vec<u8>)->i32{Self::restore_state(&data)}
            fn manifest() -> String {
                Self::manifest()
            }
            fn load(config: String) -> i32 {
                Self::load(&config)
            }
            fn enable() -> i32 {
                Self::enable()
            }
            fn disable() -> i32 {
                Self::disable()
            }
            fn on_command(sender: u64, arguments: String, user: u64) -> i32 {
                Self::command(sender, &arguments, user)
            }
            fn on_parsed_command(
                sender: u64,
                arguments: Vec<bindings::CommandArgument>,
                user: u64,
            ) -> i32 {
                Self::parsed_command(sender, &arguments, user)
            }
            fn on_suggestion(request: bindings::SuggestionRequest, user: u64) -> i32 {
                Self::suggestion(&request, user)
            }
            fn on_task(player: u64, user: u64) -> i32 {
                Self::task(player, user)
            }
            fn on_retired(user: u64) -> i32 {
                Self::retired(user)
            }
            fn on_chunk(chunk: Option<bindings::ChunkCopy>, user: u64) -> i32 {
                Self::chunk(chunk, user)
            }
            fn on_islands_merged(
                slot: u64,
                kept: String,
                dropped: String,
                user: u64,
            ) -> Result<String, i32> {
                Self::merged(slot, &kept, &dropped, user)
            }
            fn on_service_call(caller: String, request: String, user: u64) -> Result<String, i32> {
                Self::service(&caller, &request, user)
            }
            $(
                fn $guest(event: bindings::$record, flags: u16, user: u64) -> i32 {
                    Self::event(Event::new(EventData::$name(event), flags), user)
                }
            )*
        }
    };
}

include!("../../wit/1.4.0/events.rs");

/// 一次事件回调。 / One event callback.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    /// 事件内容。 / The payload.
    pub data: EventData,
    /// 事件里的玩家句柄，没有时为零。 / The event's player handle, or zero.
    pub player: u64,
    flags: u16,
}

impl Event {
    /// `PreLogin` 和 `LoginVerdict` 里：拒绝登录，原因是纯文字。
    /// In `PreLogin` and `LoginVerdict`: refuse the login with a plain text reason.
    pub fn deny_login(&mut self, reason: &str) -> Result<(), crate::Status> {
        match self.data {
            EventData::PreLogin(_) => bindings::network_reply(reason),
            // 213 收 JSON，字符串本身就是合法的组件。 / 213 takes JSON, and a JSON string is a component.
            EventData::LoginVerdict(_) => {
                bindings::network_reply(&serde_json::Value::from(reason).to_string())
            }
            _ => return Err(crate::Status::INVALID),
        }
        .map_err(crate::Status)?;
        self.set_cancelled(true);
        Ok(())
    }
    /// 同 [`Self::deny_login`]，原因是 JSON 组件，能带颜色和翻译。
    /// As [`Self::deny_login`], with a JSON component for colors and translations.
    ///
    /// ```no_run
    /// # use bamboo_wasm::{Event, EventData, Status, abi};
    /// # fn check(event: &mut Event) -> Result<(), Status> {
    /// if let EventData::LoginVerdict(login) = &event.data {
    ///     if login.verdict == abi::VERDICT_FULL && login.name == "Owner" {
    ///         event.set_cancelled(false); // 满员也放行 / let in although the server is full
    ///     } else if login.name == "Griefer" {
    ///         event.deny_login_json(r#"{"text":"你被请出去了","color":"red"}"#)?;
    ///     }
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn deny_login_json(&mut self, json: &str) -> Result<(), crate::Status> {
        if !matches!(
            self.data,
            EventData::PreLogin(_) | EventData::LoginVerdict(_)
        ) {
            return Err(crate::Status::INVALID);
        }
        bindings::deny_login_json(json).map_err(crate::Status)?;
        self.set_cancelled(true);
        Ok(())
    }
    /// 改这次查询的服务器列表。`json` 里写要改的几项，没写的保持原样，名字和 `listing` 里的一样；
    /// 有一项不合格就返回 `INVALID`，整份都不改。
    /// Change the listing of this ping. `json` holds the fields to change, named as in `listing`;
    /// those left out stay as they were. One bad field returns `INVALID` and changes nothing.
    pub fn set_server_list(&self, json: &str) -> Result<(), crate::Status> {
        if !matches!(self.data, EventData::ServerListPing(_)) {
            return Err(crate::Status::INVALID);
        }
        bindings::network_reply(json).map_err(crate::Status)
    }

    pub(crate) fn new(data: EventData, flags: u16) -> Self {
        Self {
            player: data.player(),
            data,
            flags,
        }
    }
    /// 事件标志的原值。只有第 0 位 [`CANCELLED`] 有定义。
    /// The raw event flags; only bit 0, [`CANCELLED`], is defined.
    pub fn flags(&self) -> u16 {
        self.flags
    }
    /// 直接改事件标志。带未定义位的值会让宿主忽略这一次的结果，平时用 [`Self::set_cancelled`]。
    /// Replace the raw flags. The host ignores this call's result when undefined bits are
    /// set; prefer [`Self::set_cancelled`].
    pub fn set_flags(&mut self, flags: u16) {
        self.flags = flags;
    }
    /// 较早的监听器是否已经取消了事件。 / Whether an earlier listener cancelled the event.
    pub fn cancelled(&self) -> bool {
        self.flags & CANCELLED != 0
    }
    /// 取消或恢复事件；回调返回后生效，返回错误也算数。
    /// Cancel or restore the event; applied when the callback returns, even with an error.
    pub fn set_cancelled(&mut self, cancelled: bool) {
        if cancelled {
            self.flags |= CANCELLED;
        } else {
            self.flags &= !CANCELLED;
        }
    }
}
