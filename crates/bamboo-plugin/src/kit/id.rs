//! 能存起来的身份：玩家和维度。 / Identities that can be stored: players and dimensions.
use crate::abi;
use std::fmt;

/// 跨回调、跨重连都认得同一名玩家的身份。要存起来或带进任务里的是它，不是
/// [`Player`](super::Player)。存成带短横线的 UUID 文本，能当 JSON 和 TOML 的键。
///
/// Identifies a player across callbacks and reconnects. Store this or move it into tasks, never a
/// [`Player`](super::Player). It serializes as a dashed UUID and works as a JSON or TOML key.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PlayerId(abi::Uuid);
impl PlayerId {
    pub(super) const NOBODY: Self = Self(abi::Uuid { high: 0, low: 0 });
    /// ABI 里的 UUID。 / The UUID as the ABI has it.
    pub fn uuid(self) -> abi::Uuid {
        self.0
    }
    pub(super) fn some(self) -> Option<Self> {
        (self != Self::NOBODY).then_some(self)
    }
}
impl From<abi::Uuid> for PlayerId {
    fn from(value: abi::Uuid) -> Self {
        Self(value)
    }
}
impl From<PlayerId> for abi::Uuid {
    fn from(value: PlayerId) -> Self {
        value.0
    }
}
impl fmt::Display for PlayerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}
impl fmt::Debug for PlayerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}
impl std::str::FromStr for PlayerId {
    type Err = String;
    fn from_str(text: &str) -> Result<Self, String> {
        let uuid = text.parse::<abi::Uuid>();
        uuid.map(Self)
            .map_err(|_| format!("“{text}”不是 UUID / is not a UUID"))
    }
}
impl serde::Serialize for PlayerId {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}
impl<'de> serde::Deserialize<'de> for PlayerId {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = <std::borrow::Cow<'_, str>>::deserialize(d)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// 三个维度。配置里写 `the_nether` 或全名都行。
/// The three dimensions. Settings accept `the_nether` as well as the full key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Dimension {
    /// `minecraft:overworld`
    #[default]
    Overworld,
    /// `minecraft:the_nether`
    Nether,
    /// `minecraft:the_end`
    End,
}
impl Dimension {
    /// 全部维度，按句柄排。 / All of them, in handle order.
    pub const ALL: [Self; 3] = [Self::Overworld, Self::Nether, Self::End];

    /// 注册名。 / Registry key.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Overworld => "minecraft:overworld",
            Self::Nether => "minecraft:the_nether",
            Self::End => "minecraft:the_end",
        }
    }
    /// ABI 里的句柄，重启也不变。 / The ABI handle, stable across restarts.
    pub const fn handle(self) -> abi::Handle {
        self as abi::Handle
    }
    /// 从 ABI 句柄还原。 / From an ABI handle.
    pub fn from_handle(handle: abi::Handle) -> Option<Self> {
        Self::ALL.get(usize::try_from(handle).ok()?).copied()
    }
    /// 从注册名还原，允许省略 `minecraft:`。
    /// From a registry key, whose `minecraft:` may be left out.
    pub fn parse(name: &str) -> Option<Self> {
        let short = name.strip_prefix("minecraft:").unwrap_or(name);
        let known = |dim: &Self| dim.name().strip_prefix("minecraft:") == Some(short);
        Self::ALL.into_iter().find(known)
    }
}
impl serde::Serialize for Dimension {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.name())
    }
}
impl<'de> serde::Deserialize<'de> for Dimension {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let name = <std::borrow::Cow<'_, str>>::deserialize(d)?;
        Self::parse(&name).ok_or_else(|| {
            let all = Self::ALL.map(Self::name).join(", ");
            serde::de::Error::custom(format!("没有维度 / no dimension {name}: {all}"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn identities_and_dimensions_survive_storage() {
        let id = PlayerId::from(abi::Uuid {
            high: 0x0123_4567_89ab_cdef,
            low: 0xfedc_ba98_7654_3210,
        });
        assert_eq!(id.to_string(), "01234567-89ab-cdef-fedc-ba9876543210");
        let book = HashMap::from([(id, Dimension::Nether)]);
        let json = serde_json::to_string(&book).unwrap();
        assert_eq!(json, format!("{{\"{id}\":\"minecraft:the_nether\"}}"));
        let back: HashMap<PlayerId, Dimension> = serde_json::from_str(&json).unwrap();
        assert_eq!(back, book);
        let end = serde_json::from_str::<Dimension>("\"the_end\"").unwrap();
        assert_eq!(end, Dimension::End);
        let error = serde_json::from_str::<Dimension>("\"moon\"").unwrap_err();
        assert!(error.to_string().contains("moon: minecraft:overworld, "));
        assert!(serde_json::from_str::<PlayerId>("\"moon\"").is_err());
    }
}
