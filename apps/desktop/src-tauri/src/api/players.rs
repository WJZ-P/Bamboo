//! 谁在线。位置、血量这些每秒在变的走实况，见 [`crate::live`]。
//! Who is online. Positions, health and the like change every second; see [`crate::live`].

use super::Context;
use crate::live::PlayersFrame;

/// 世界里的人，和最后推出去的那份一样；没在运行时是空的。
/// Whoever is in the world, the same as was pushed last; empty while the server is stopped.
pub fn list(cx: Context<'_>) -> PlayersFrame {
    cx.backend.watchers.players()
}
