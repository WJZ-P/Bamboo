//! 时长：`1d12h`、`30m`、`perm`，封禁、冷却、限时权限都用它。
//! Lengths of time as `1d12h`, `30m` or `perm`, for bans, cooldowns and timed permissions.
use super::{core::Core, text::Text};
use crate::abi;
use std::{fmt, str::FromStr, time::Duration};

/// 一段时长，或者永久。写在命令和配置里是 `1d12h`、`30m`、`perm`；显示给人看用
/// [`Server::span`](super::Server::span)，按他的语言写成「1 天 12 小时」。
///
/// A length of time, or forever. Commands and settings write it as `1d12h`, `30m` or `perm`;
/// [`Server::span`](super::Server::span) shows it to someone in their language as "1 day 12 hours".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Span(u64);
/// 永久比什么都长。 / Forever is longer than anything.
const FOREVER: u64 = u64::MAX;
/// 单位、秒数和文案的键。一个月按 30 天，一年按 365 天。
/// Units, their seconds and phrase keys. A month is 30 days and a year 365.
const UNITS: [(&str, u64, &str); 7] = [
    ("y", 31_536_000, "years"),
    ("mo", 2_592_000, "months"),
    ("w", 604_800, "weeks"),
    ("d", 86_400, "days"),
    ("h", 3_600, "hours"),
    ("m", 60, "minutes"),
    ("s", 1, "seconds"),
];
impl Span {
    /// 永久。 / Forever.
    pub const FOREVER: Self = Self(FOREVER);

    /// 这么多秒。 / This many seconds.
    pub const fn seconds(seconds: u64) -> Self {
        Self(seconds)
    }
    /// 这么多刻，不到一秒的往上算。 / This many ticks, rounded up to whole seconds.
    pub const fn ticks(ticks: u64) -> Self {
        Self(ticks.div_ceil(20))
    }
    /// 多少秒，永久是 `None`。 / Its seconds, `None` for forever.
    pub const fn as_seconds(self) -> Option<u64> {
        match self.0 {
            FOREVER => None,
            seconds => Some(seconds),
        }
    }
    /// 给系统时间用，永久是 `None`。 / For use with system time, `None` for forever.
    pub fn as_duration(self) -> Option<Duration> {
        self.as_seconds().map(Duration::from_secs)
    }
    /// 多少刻，太长和永久是最大值。 / Its ticks, the maximum when too long or forever.
    pub fn as_ticks(self) -> u32 {
        u32::try_from(self.0.saturating_mul(20)).unwrap_or(u32::MAX)
    }
    fn parts(self) -> impl Iterator<Item = (u64, &'static str, &'static str)> {
        let mut rest = self.0;
        UNITS.into_iter().filter_map(move |(unit, size, key)| {
            let count = rest / size;
            rest %= size;
            (count > 0).then_some((count, unit, key))
        })
    }
    /// 最多写最大的两级，够看了。 / At most the two largest units, which is enough to read.
    pub(super) fn show(self, core: &Core, listener: abi::Handle) -> Text {
        let phrase = |key: &str, n: u64| {
            let key = format!("bamboo.{key}");
            core.phrase(listener, &key, &[("n", n.into())])
        };
        if self == Self::FOREVER {
            return phrase("forever", 0);
        }
        let mut parts: Vec<_> = self.parts().take(2).collect();
        if parts.is_empty() {
            parts.push((0, "s", "seconds"));
        }
        let parts = parts.into_iter().map(|(n, _, key)| match n {
            1 => phrase(key.trim_end_matches('s'), 1),
            _ => phrase(key, n),
        });
        Text::join(parts, " ")
    }
}
impl fmt::Display for Span {
    /// 写回 `1d12h` 这种写法。 / Written back as `1d12h`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            FOREVER => f.write_str("perm"),
            0 => f.write_str("0s"),
            _ => self
                .parts()
                .try_for_each(|(count, unit, _)| write!(f, "{count}{unit}")),
        }
    }
}
impl FromStr for Span {
    type Err = String;
    fn from_str(text: &str) -> Result<Self, String> {
        let bad = || {
            format!(
                "“{text}”不是时长，要写成 1d12h、30m 或 perm / is not a length of time, write 1d12h, 30m or perm"
            )
        };
        let lower = text.trim().to_ascii_lowercase();
        if ["perm", "permanent", "forever"].contains(&lower.as_str()) {
            return Ok(Self::FOREVER);
        }
        let (mut rest, mut total) = (lower.as_str(), 0u64);
        while !rest.is_empty() {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            let (count, tail) = rest.split_at(digits);
            let letters = tail.bytes().take_while(u8::is_ascii_alphabetic).count();
            let (unit, tail) = tail.split_at(letters);
            let (_, size, _) = UNITS.iter().find(|known| known.0 == unit).ok_or_else(bad)?;
            let count: u64 = count.parse().map_err(|_| bad())?;
            total = count
                .checked_mul(*size)
                .and_then(|part| total.checked_add(part))
                .filter(|total| *total < FOREVER)
                .ok_or_else(bad)?;
            rest = tail;
        }
        match lower.is_empty() {
            true => Err(bad()),
            false => Ok(Self(total)),
        }
    }
}
impl serde::Serialize for Span {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}
impl<'de> serde::Deserialize<'de> for Span {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = <std::borrow::Cow<'_, str>>::deserialize(d)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_read_and_write_the_same() {
        for (text, seconds, back) in [
            ("1d12h", 129_600, "1d12h"),
            ("30m", 1800, "30m"),
            ("90M", 5400, "1h30m"),
            ("1mo2w", 3_801_600, "1mo2w"),
            ("0s", 0, "0s"),
            ("1y1s", 31_536_001, "1y1s"),
        ] {
            let span: Span = text.parse().unwrap();
            assert_eq!(
                (span.as_seconds(), span.to_string().as_str()),
                (Some(seconds), back)
            );
        }
        let forever: Span = "PERM".parse().unwrap();
        assert_eq!((forever, forever.as_seconds()), (Span::FOREVER, None));
        assert!(forever > Span::seconds(u64::MAX - 1));
        assert_eq!(
            (forever.to_string(), forever.as_ticks()),
            ("perm".into(), u32::MAX)
        );
        for bad in [
            "",
            "d",
            "12",
            "1x",
            "1d 2h",
            "-1d",
            "99999999999999y",
            "1d12",
        ] {
            assert!(bad.parse::<Span>().is_err(), "{bad}");
        }
        let json = serde_json::to_string(&Span::seconds(60)).unwrap();
        assert_eq!(json, "\"1m\"");
        assert_eq!(
            serde_json::from_str::<Span>(&json).unwrap(),
            Span::seconds(60)
        );
        assert_eq!(Span::ticks(21), Span::seconds(2));
    }
}
