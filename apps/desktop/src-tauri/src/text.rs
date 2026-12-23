//! 给用户看的话，中英各一份，界面按语言挑一份。出错的原因走这里；事件和状态只给数据，由
//! 界面自己拼句子。
//!
//! Text for the user in both languages; the UI shows one. Errors come this way. Events and
//! states are data only and the UI words them.

use std::{borrow::Cow, fmt, io};

use mc_bamboo_server::backup::Reason;
use serde::Serialize;

/// 一句话，中英各一份。请求没做成时返回它。
/// A sentence in both languages, returned when a request fails.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Text {
    pub zh: Cow<'static, str>,
    pub en: Cow<'static, str>,
}

/// 请求的结果。 / The outcome of a request.
pub type Answer<T> = Result<T, Text>;

impl Text {
    pub fn new(zh: impl Into<Cow<'static, str>>, en: impl Into<Cow<'static, str>>) -> Self {
        Self {
            zh: zh.into(),
            en: en.into(),
        }
    }
}

/// 只有一种写法的话，两边都用它：系统给的原文，或者还没配英文的旧文案。
/// Text that exists in one form only serves both: the system's own words, or an older message
/// without its English half yet.
impl From<String> for Text {
    fn from(text: String) -> Self {
        Self::new(text.clone(), text)
    }
}

impl From<&'static str> for Text {
    fn from(text: &'static str) -> Self {
        Self::new(text, text)
    }
}

/// 备份、恢复没做成的原因自己带着两种说法。 / A failed backup or restore brings both halves.
impl From<Reason> for Text {
    fn from(reason: Reason) -> Self {
        Self::new(reason.zh, reason.en)
    }
}

impl From<io::Error> for Text {
    fn from(error: io::Error) -> Self {
        Reason::of(&error).into()
    }
}

/// 日志和命令行里两种都写。 / Logs and the terminal show both.
impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.zh == self.en {
            f.write_str(&self.zh)
        } else {
            write!(f, "{} / {}", self.zh, self.en)
        }
    }
}

/// `text!("端口 {port} 已被占用", "Port {port} is already in use")`：两边都按 `format!` 填变量。
/// Both halves take captured variables like `format!`.
macro_rules! text {
    ($zh:literal, $en:literal $(,)?) => {
        $crate::text::Text::new(format!($zh), format!($en))
    };
}
pub(crate) use text;

/// 接口定好了、还没接上的请求。 / A request that is agreed on but not wired up yet.
pub fn not_yet<T>() -> Answer<T> {
    Err(Text::new("这个功能还没做好", "This is not implemented yet"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_halves_fill_in_the_same_variables() {
        let port = 25565;
        let text = text!("端口 {port} 已被占用", "Port {port} is already in use");
        assert_eq!(text.zh, "端口 25565 已被占用");
        assert_eq!(
            serde_json::to_value(&text).unwrap()["en"],
            "Port 25565 is already in use"
        );
        assert_eq!(Text::from("disk full".to_owned()).to_string(), "disk full");
    }
}
