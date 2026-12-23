//! 客户端对话框。 / Client dialogs.
use super::{
    error::{Result, blame},
    player::{Player, Whole},
    text::{Click, Text},
};
use serde_json::{Value, json};

/// 客户端对话框：标题、几段话、一排排按钮。按钮能执行命令、填命令、开网址或复制；要跑插件里的闭包用
/// [`Menu`](super::Menu)。
///
/// A client dialog: a title, some text and rows of buttons that run or suggest a command, open a
/// URL or copy. For buttons that run closures use a [`Menu`](super::Menu).
pub struct Dialog {
    title: Text,
    body: Vec<Value>,
    columns: u8,
    actions: Vec<Value>,
}
impl Dialog {
    /// 按钮排成几列，1–4。 / With buttons in one to four columns.
    pub fn new(title: impl Into<Text>, columns: u8) -> Self {
        Self {
            title: title.into(),
            body: Vec::new(),
            columns: columns.clamp(1, 4),
            actions: Vec::new(),
        }
    }
    /// 加一段话。 / Adds a paragraph.
    #[must_use]
    pub fn say(mut self, text: impl Into<Text>) -> Self {
        let text = text.into().value();
        self.body
            .push(json!({ "type": "minecraft:plain_message", "contents": text }));
        self
    }
    /// 加一个按钮。`tip` 是悬浮提示，空文本表示没有。
    /// Adds a button. `tip` is its tooltip, and empty text means none.
    #[must_use]
    pub fn button(mut self, label: impl Into<Text>, tip: impl Into<Text>, click: Click) -> Self {
        let tip = tip.into();
        let (kind, field, value) = click.parts();
        let mut action = json!({
            "label": label.into().value(),
            "action": { "type": format!("minecraft:{kind}"), field: value },
        });
        if !tip.plain().is_empty() {
            action["tooltip"] = tip.value();
        }
        self.actions.push(action);
        self
    }
    /// 一个按钮都没有，这样的打不开。 / Whether it has no button, in which case it cannot open.
    pub fn is_empty(&self) -> bool {
        self.actions.is_empty()
    }
    /// 打开。 / Opens it.
    #[track_caller]
    pub fn open<R: Whole>(self, player: Player<'_, R>) -> Result {
        blame!({
            let close = player.phrase("bamboo.close", &[]).value();
            let mut dialog = json!({
                "type": "minecraft:multi_action", "title": self.title.value(), "pause": false,
                "columns": self.columns, "actions": self.actions, "exit_action": { "label": close },
            });
            if !self.body.is_empty() {
                dialog["body"] = self.body.into();
            }
            let api = player.server.core.api;
            Ok(api.show_dialog(player.handle(), &dialog.to_string())?)
        })
    }
}
