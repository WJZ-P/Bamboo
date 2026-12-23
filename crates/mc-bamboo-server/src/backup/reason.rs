//! 备份、恢复没做成的原因，中英各一份，装在 `io::Error` 里带出去。
//! Why a backup or restore failed, in both languages, carried inside an `io::Error`.

use std::{error::Error, fmt, io};

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reason {
    pub zh: String,
    pub en: String,
}

impl Reason {
    /// 一个错误给人看的样子；系统给的原文两边一样。
    /// An error as people read it. The system's own words serve both languages.
    pub fn of(error: &io::Error) -> Self {
        let inner = error.get_ref().and_then(|inner| inner.downcast_ref());
        if let Some(reason) = inner {
            return Self::clone(reason);
        }
        let text = error.to_string();
        if matches!(
            error.kind(),
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
        ) {
            return Self {
                zh: format!("磁盘满了：{text}"),
                en: format!("The disk is full: {text}"),
            };
        }
        Self {
            zh: text.clone(),
            en: text,
        }
    }

    pub(crate) fn error(kind: io::ErrorKind, zh: &str, en: &str) -> io::Error {
        io::Error::new(
            kind,
            Self {
                zh: zh.to_owned(),
                en: en.to_owned(),
            },
        )
    }

    /// 在原因前面说清是哪一步没成。 / Say which step failed before the reason.
    pub(super) fn before(zh: &str, en: &str, error: &io::Error) -> io::Error {
        let why = Self::of(error);
        Self::error(
            error.kind(),
            &format!("{zh}：{}", why.zh),
            &format!("{en}: {}", why.en),
        )
    }
}

/// 命令行和日志里两种都写。 / The terminal and the log show both.
impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.zh == self.en {
            f.write_str(&self.zh)
        } else {
            write!(f, "{} / {}", self.zh, self.en)
        }
    }
}

impl Error for Reason {}
