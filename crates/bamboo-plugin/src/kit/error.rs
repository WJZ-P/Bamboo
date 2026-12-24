//! 处理函数的错误。返回 `Err` 只算这一次没做成；`say` 是给触发者看的话，不算故障。
//! Handler errors. `Err` fails only that call; `say` is a line for whoever triggered it, not a
//! failure.
use super::text::Text;
use crate::{Status, abi};
use std::{fmt, panic::Location};

/// 出错的地方算在插件调用 SDK 的那一行；闭包里插件自己的错误不动。
/// Puts a failure at the line where the plugin called the SDK. The plugin's own errors from within
/// its closures stay where they are.
pub(super) fn located<T>(
    at: &'static Location<'static>,
    f: impl FnOnce() -> Result<T>,
) -> Result<T> {
    const HERE: &str = file!();
    let sdk = &HERE[..HERE.len() - "kit/error.rs".len()];
    f().map_err(|mut error| {
        if error.0.at.file().starts_with(sdk) {
            error.0.at = at;
        }
        error
    })
}
/// 包住公开方法的内容，方法上写 `#[track_caller]`。
/// Wraps the body of a public method marked `#[track_caller]`.
macro_rules! blame {
    ($body:expr) => {
        $crate::kit::error::located(std::panic::Location::caller(), || $body)
    };
}
pub(super) use blame;

/// 处理函数的返回值。 / What handlers return.
pub type Result<T = (), E = Error> = std::result::Result<T, E>;

/// 一次失败：原因、发生的源码位置、调用方补充的说明。
/// A failure: its cause, where in the source it happened, and notes added by callers.
pub struct Error(Box<Inner>);

struct Inner {
    cause: Cause,
    at: &'static Location<'static>,
    notes: Vec<String>,
}

enum Cause {
    Host(Status),
    Gone(Gone),
    Say(Text),
    Other(String),
}

/// 等的那件事为什么没成。 / Why something awaited did not happen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Gone {
    /// 区块没加载。 / The chunk is not loaded.
    NotLoaded,
    /// 玩家不在线。 / The player is offline.
    Offline,
    /// 被监听器或玩家的状态拒绝。 / Refused by a listener or the player's state.
    Refused,
    /// 被后来的同一种请求替换。 / Replaced by a later request.
    Replaced,
    /// 等太久了。 / Timed out.
    Timeout,
    /// 目标没了，或者说不清原因。 / The target is gone, or the reason is unknown.
    Vanished,
    /// 关服或插件停用。 / The server or the plugin is stopping.
    Stopping,
}
impl Gone {
    pub(super) fn from_code(code: u8) -> Self {
        match code {
            abi::RETIRED_NOT_LOADED => Self::NotLoaded,
            abi::RETIRED_OFFLINE => Self::Offline,
            abi::RETIRED_REFUSED => Self::Refused,
            abi::RETIRED_REPLACED => Self::Replaced,
            abi::RETIRED_TIMEOUT => Self::Timeout,
            abi::RETIRED_STOPPING => Self::Stopping,
            _ => Self::Vanished,
        }
    }
    /// 反过来，说不清原因的是 255，不会是 0。 / The reverse; an unknown reason is 255, never 0.
    pub(super) fn code(self) -> u8 {
        match self {
            Self::NotLoaded => abi::RETIRED_NOT_LOADED,
            Self::Offline => abi::RETIRED_OFFLINE,
            Self::Refused => abi::RETIRED_REFUSED,
            Self::Replaced => abi::RETIRED_REPLACED,
            Self::Timeout => abi::RETIRED_TIMEOUT,
            Self::Stopping => abi::RETIRED_STOPPING,
            Self::Vanished => u8::MAX,
        }
    }
    fn why(self) -> &'static str {
        match self {
            Self::NotLoaded => "区块没加载 / the chunk is not loaded",
            Self::Offline => "玩家不在线 / the player is offline",
            Self::Refused => "被拒绝了 / it was refused",
            Self::Replaced => "被后来的请求替换 / a later request replaced it",
            Self::Timeout => "等太久了 / it timed out",
            Self::Vanished => "目标没了 / the target is gone",
            Self::Stopping => "正在关服 / the server is stopping",
        }
    }
    /// 人走了、服停了是常事，不用记日志。 / Leaving and stopping are routine and not logged.
    fn routine(self) -> bool {
        matches!(
            self,
            Self::Offline | Self::Vanished | Self::Stopping | Self::Replaced
        )
    }
}

impl Error {
    /// 插件自己的故障，写进日志。 / A failure of the plugin's own, written to the log.
    #[track_caller]
    pub fn new(message: impl Into<String>) -> Self {
        Self::build(Cause::Other(message.into()))
    }
    /// 说给触发者听的话：命令里回给发送者，事件和玩家任务里发给那名玩家，都不记日志，也不算出错。
    ///
    /// A line for whoever triggered this: the sender of a command, or the player of an event or
    /// task. It is not logged and does not count as an error.
    #[track_caller]
    pub fn say(text: impl Into<Text>) -> Self {
        Self::build(Cause::Say(text.into()))
    }
    #[track_caller]
    pub(super) fn gone(why: Gone) -> Self {
        Self::build(Cause::Gone(why))
    }
    /// 等的那件事为什么没成；别的错误没有。
    /// Why an awaited step did not happen, `None` for other errors.
    pub fn why_gone(&self) -> Option<Gone> {
        match self.0.cause {
            Cause::Gone(why) => Some(why),
            _ => None,
        }
    }
    #[track_caller]
    fn build(cause: Cause) -> Self {
        Self(Box::new(Inner {
            cause,
            at: Location::caller(),
            notes: Vec::new(),
        }))
    }
    /// 宿主返回的状态码；不是宿主调用失败时没有。
    /// The status the host returned, `None` when no host call failed.
    pub fn status(&self) -> Option<Status> {
        match self.0.cause {
            Cause::Host(status) => Some(status),
            _ => None,
        }
    }
    /// 失败处的源码位置。 / Where in the source it failed.
    pub fn at(&self) -> &'static Location<'static> {
        self.0.at
    }
    pub(super) fn spoken(&self) -> Option<&Text> {
        match &self.0.cause {
            Cause::Say(text) => Some(text),
            _ => None,
        }
    }
    pub(super) fn routine(&self) -> bool {
        self.why_gone().is_some_and(Gone::routine)
    }
    /// 交回宿主的状态码，让它计数、丢掉没提交的修改。
    /// The status handed back so the host counts the failure and drops uncommitted edits.
    pub(super) fn verdict(&self) -> Status {
        match self.0.cause {
            Cause::Host(status) if status != Status::OK && status != Status::PANICKED => status,
            _ => Status::REFUSED,
        }
    }
}

fn why(status: Status) -> &'static str {
    match status {
        Status::NO_CONTEXT => {
            "这里碰不到世界，投一个任务过去再做 / no world access here, schedule a task"
        }
        Status::NOT_OWNED => {
            "目标不在当前岛上，用 server.with(id) 或 server.at(..) 投过去 / the target is on another island, use server.with(id) or server.at(..)"
        }
        Status::NOT_FOUND => "没有这个东西 / no such thing",
        Status::INVALID => "参数不对 / a bad argument",
        Status::TOO_OLD => "服务端太旧，没有这个函数 / the server is too old for this function",
        Status::UNAVAILABLE => {
            "这里做不了：这个回调只借到部分状态就用 defer 推到下一刻，或者服务端还没接上它 / not possible here: defer it if this callback borrows only part of the state, or the server does not provide it yet"
        }
        Status::REFUSED => {
            "现在的状态不允许，或被别的监听器否决 / refused by the current state or another listener"
        }
        Status::BUSY => "过一会儿再试 / try again later",
        Status::GONE => "人走了，或者实体没了 / the player or entity is gone",
        _ => "",
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for note in self.0.notes.iter().rev() {
            write!(f, "{note}: ")?;
        }
        match &self.0.cause {
            Cause::Host(status) => match why(*status) {
                "" => write!(f, "{status}"),
                why => write!(f, "{status} ({why})"),
            },
            Cause::Gone(gone) => f.write_str(gone.why()),
            Cause::Say(text) => f.write_str(&text.plain()),
            Cause::Other(message) => f.write_str(message),
        }
    }
}
impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self} [{}:{}]", self.0.at.file(), self.0.at.line())
    }
}

impl From<Status> for Error {
    #[track_caller]
    fn from(status: Status) -> Self {
        Self::build(Cause::Host(status))
    }
}
macro_rules! plain {
    ($($ty:ty),* $(,)?) => {$(
        impl From<$ty> for Error {
            #[track_caller]
            fn from(error: $ty) -> Self {
                Self::new(error.to_string())
            }
        }
    )*};
}
plain!(
    std::io::Error,
    std::fmt::Error,
    std::num::ParseIntError,
    std::num::ParseFloatError,
    std::str::Utf8Error,
    std::string::FromUtf8Error,
    serde_json::Error,
    super::markup::MarkupError,
    crate::PayError,
    crate::AmountError,
    Box<dyn std::error::Error>,
    Box<dyn std::error::Error + Send + Sync>,
);

/// 给失败补一句话，或者换成说给触发者听的话。`Option` 也能用。
/// Adds a note to a failure, or turns it into a line for whoever triggered it. Works on `Option`.
pub trait ResultExt<T> {
    /// 日志里在原因前面加一句。 / Puts a note before the cause in the log.
    #[track_caller]
    fn context(self, note: impl Into<String>) -> Result<T>;
    /// 不当故障处理，直接把这句话说给触发者。
    /// Not a failure: tells this line to whoever triggered it.
    #[track_caller]
    fn say(self, text: impl Into<Text>) -> Result<T>;
}
impl<T, E: Into<Error>> ResultExt<T> for std::result::Result<T, E> {
    #[track_caller]
    fn context(self, note: impl Into<String>) -> Result<T> {
        match self {
            Ok(value) => Ok(value),
            Err(error) => {
                let mut error = error.into();
                error.0.notes.push(note.into());
                Err(error)
            }
        }
    }
    #[track_caller]
    fn say(self, text: impl Into<Text>) -> Result<T> {
        match self {
            Ok(value) => Ok(value),
            Err(_) => Err(Error::say(text)),
        }
    }
}
impl<T> ResultExt<T> for Option<T> {
    #[track_caller]
    fn context(self, note: impl Into<String>) -> Result<T> {
        match self {
            Some(value) => Ok(value),
            None => Err(Error::new(note)),
        }
    }
    #[track_caller]
    fn say(self, text: impl Into<Text>) -> Result<T> {
        match self {
            Some(value) => Ok(value),
            None => Err(Error::say(text)),
        }
    }
}

/// 处理函数可以什么都不返回，也可以返回 [`Result`]。
///
/// 故意不收 `Result<(), Status>`：只有一种 `Result` 时闭包里用 `?` 不用再标返回类型。
///
/// Handlers return nothing or a [`Result`]. `Result<(), Status>` is left out on purpose: with a
/// single `Result`, closures can use `?` without naming their return type.
#[diagnostic::on_unimplemented(
    message = "处理函数不能返回 `{Self}` / a handler cannot return `{Self}`",
    label = "什么都不返回，或者返回 `Result` / return nothing or `Result`",
    note = "最后一行多写了一个值时，在它后面加分号 / add a semicolon if the last line is a stray value"
)]
pub trait Outcome {
    /// 统一成 [`Result`]。 / As a [`Result`].
    fn into_result(self) -> Result;
}
impl Outcome for () {
    fn into_result(self) -> Result {
        Ok(())
    }
}
impl Outcome for Result {
    fn into_result(self) -> Result {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn question_marks_remember_where_they_were() {
        fn host() -> std::result::Result<(), Status> {
            Err(Status::NOT_OWNED)
        }
        fn handler() -> Result {
            host()?; // 这一行 / this line
            Ok(())
        }
        let error = handler().unwrap_err();
        assert_eq!(error.at().line(), line!() - 4);
        assert!(error.at().file().ends_with("error.rs"));
        assert_eq!(error.status(), Some(Status::NOT_OWNED));
        let noted = host().context("读对手的血量").unwrap_err();
        assert_eq!(noted.at().line(), line!() - 1);
        let shown = noted.to_string();
        assert!(shown.starts_with("读对手的血量: NOT_OWNED ("), "{shown}");
        let spoken = None::<u8>.say("没有这个家。").unwrap_err();
        assert_eq!(spoken.spoken().unwrap().plain(), "没有这个家。");
        // 交回宿主的永远是失败，也不会被当成 panic。
        // The verdict is always a failure and never mistaken for a panic.
        for status in [Status::OK, Status::PANICKED] {
            assert_eq!(Error::from(status).verdict(), Status::REFUSED);
        }
    }
}
