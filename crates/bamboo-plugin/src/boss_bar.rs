//! 自有 Boss 栏。 / Owned boss bars.
use crate::{
    Api, Status, abi,
    context::{bytes, result},
};
use serde::Deserialize;

/// 插件自有 Boss 栏的快照。 / Snapshot of one plugin-owned boss bar.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct BossBar {
    /// JSON 标题组件。 / JSON title component.
    pub title: serde_json::Value,
    /// 0 到 1 的进度。 / Progress from zero to one.
    pub progress: f32,
    /// 颜色编号。 / Color ID.
    pub color: u8,
    /// 样式编号。 / Overlay ID.
    pub style: u8,
    /// 已选玩家的 UUID 高低位，含暂时离线的玩家。 / Selected players' UUID pairs, including offline players.
    pub players: Vec<(u64, u64)>,
}

/// 自有 Boss 栏的一条改动。 / One change to an owned boss bar.
pub enum BossBarEdit<'a> {
    /// 创建，标题为 JSON 组件。 / Create with a JSON title component.
    Create(&'a str),
    /// 删除。 / Remove.
    Remove,
    /// 修改 JSON 标题。 / Set a JSON title.
    Title(&'a str),
    /// 进度，0 到 1。 / Progress, from zero to one.
    Progress(f32),
    /// 颜色，按粉、蓝、红、绿、黄、紫、白排列。 / Color in pink, blue, red, green, yellow, purple, white order.
    Color(u8),
    /// 样式，按连续、6、10、12、20 格排列。 / Overlay in continuous, 6, 10, 12, 20 notch order.
    Style(u8),
    /// 向在线玩家显示或隐藏。选择随 UUID 保留到重连。 / Show or hide for an online player, retaining their UUID for reconnects.
    Viewer(abi::Handle, bool),
}

impl Api {
    /// 读取自有 Boss 栏。 / Read an owned boss bar.
    pub fn boss_bar(self, id: &str) -> Result<BossBar, Status> {
        let f = self.0.boss_bar_read.ok_or(Status::TOO_OLD)?;
        let data = bytes(|out| unsafe { f(abi::Str::borrowed(id), out) })?;
        serde_json::from_slice(&data).map_err(|_| Status::INVALID)
    }

    /// 排队修改自有 Boss 栏。 / Queue a change to an owned boss bar.
    pub fn edit_boss_bar(self, id: &str, edit: BossBarEdit<'_>) -> Result<(), Status> {
        let f = self.0.boss_bar_write.ok_or(Status::TOO_OLD)?;
        let (operation, value, player, title) = match edit {
            BossBarEdit::Create(title) => (abi::BOSS_CREATE, 0, 0, title),
            BossBarEdit::Remove => (abi::BOSS_REMOVE, 0, 0, ""),
            BossBarEdit::Title(title) => (abi::BOSS_TITLE, 0, 0, title),
            BossBarEdit::Progress(value) => (abi::BOSS_PROGRESS, value.to_bits(), 0, ""),
            BossBarEdit::Color(value) => (abi::BOSS_COLOR, u32::from(value), 0, ""),
            BossBarEdit::Style(value) => (abi::BOSS_STYLE, u32::from(value), 0, ""),
            BossBarEdit::Viewer(player, true) => (abi::BOSS_ADD_VIEWER, 0, player, ""),
            BossBarEdit::Viewer(player, false) => (abi::BOSS_REMOVE_VIEWER, 0, player, ""),
        };
        result(unsafe {
            f(
                operation,
                abi::Str::borrowed(id),
                value,
                player,
                abi::Str::borrowed(title),
            )
        })
    }
}
