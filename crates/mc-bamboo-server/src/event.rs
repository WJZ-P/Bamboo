//! 服务端对外广播的事件。

/// 一名在线玩家的公开信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerInfo {
    pub name: String,
    /// 带连字符的 UUID 字符串。
    pub uuid: String,
}

/// 服务端运行中发生的事件，界面可以订阅它们来刷新显示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerEvent {
    /// 真的进了世界；还在读条的不算。 / Really in the world, not still loading.
    PlayerJoined(PlayerInfo),
    /// 进过世界的人走了。 / Someone who was in the world left.
    PlayerLeft(PlayerInfo),
    /// 登录了，没进到世界里就断了。 / Logged in, but gone before getting into the world.
    LoginEnded(PlayerInfo),
}
