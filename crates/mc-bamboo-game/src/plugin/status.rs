//! 插件出了什么事，告诉管得着的人：开服汇总、`/plugins`、进服提醒、运行中停用的通知。
//! Telling those in charge what happened to plugins: the summary at startup, `/plugins`, a reminder
//! on joining and a notice when one stops.
use mc_bamboo_plugin::{
    HookTable,
    words::{self, Row, Standing, Trouble, Words},
};
use mc_bamboo_protocol::text::{Color, Component};

use crate::{
    command::{console, feedback::success, source},
    inbound::PlayerId,
    region::Region,
};

/// 看得到状态、收得到提醒的命令等级。 / The level that sees details and gets notices.
const ADMIN: u8 = 3;
/// 说给服主听的几行用这个目标，和插件自己的 `plugin::编号` 分开。
/// The log target of lines for the owner, apart from the plugins' own `plugin::id`.
pub(crate) const LOG: &str = "bamboo::plugins";

/// 启用完以后在日志里说一次，中英各一行。 / Once in the log after enabling, a line per language.
pub(crate) fn log_summary(hooks: &HookTable) {
    let Some(report) = hooks.report() else { return };
    let ids: Vec<_> = hooks.plugins().iter().map(|p| p.id()).collect();
    crate::diagnostics::native::set_plugins(&ids);
    let rows = hooks.rows();
    if !rows.is_empty() {
        match words::summary(&rows) {
            (words, true) => {
                tracing::error!(target: LOG, "{}", words.zh);
                tracing::error!(target: LOG, "{}", words.en);
            }
            (words, false) => {
                tracing::info!(target: LOG, "{}", words.zh);
                tracing::info!(target: LOG, "{}", words.en);
            }
        }
    }
    for stray in report.strays() {
        let words = stray.trouble.whole();
        tracing::warn!(target: LOG, "plugins/{}：{}", stray.file, words.zh);
        tracing::warn!(target: LOG, "plugins/{}: {}", stray.file, words.en);
    }
    // 启用失败的已经在汇总里了。 / Failed enables are in the summary already.
    hooks.newly_stopped();
}

fn heading(rows: &[Row]) -> (String, String) {
    let count = |standing| rows.iter().filter(|row| row.standing == standing).count();
    let (mut zh, mut en) = (Vec::new(), Vec::new());
    for (standing, chinese, english) in [
        (Standing::Running, "在跑", "running"),
        (Standing::Stopped, "出错停用", "stopped by an error"),
        (Standing::NotLoaded, "没装上", "not loaded"),
        (Standing::TurnedOff, "关着", "turned off"),
    ] {
        let count = count(standing);
        if count != 0 || standing == Standing::Running {
            zh.push(format!("{chinese} {count}"));
            en.push(format!("{count} {english}"));
        }
    }
    (
        format!("插件：{}", zh.join("，")),
        format!("Plugins: {}", en.join(", ")),
    )
}

/// 管理员看的清单，一项一行；`language` 是空的就两种语言都写（控制台）。
/// The list for administrators, one line each; both languages without a `language` (the console).
fn lines(hooks: &HookTable, language: Option<&str>) -> Vec<(String, Color)> {
    let say = |zh: String, en: String, color: Color| {
        let words = Words { zh, en };
        match language {
            Some(language) => vec![(words.for_language(language).to_owned(), color)],
            None if words.zh == words.en => vec![(words.zh, color)],
            None => vec![(words.zh, color), (words.en, color)],
        }
    };
    let rows = hooks.rows();
    let (zh, en) = heading(&rows);
    let mut out = say(zh, en, Color::White);
    for row in &rows {
        let name = &row.name;
        out.extend(match (&row.trouble, row.errors) {
            (Some(trouble), _) => {
                let words = trouble.whole();
                let (zh, en, color) = match row.standing {
                    Standing::Stopped => ("停用", "stopped", Color::Red),
                    Standing::TurnedOff => ("关着", "off", Color::Gray),
                    _ => ("没装上", "not loaded", Color::Red),
                };
                say(
                    format!("  [{zh}] {name}：{}", words.zh),
                    format!("  [{en}] {name}: {}", words.en),
                    color,
                )
            }
            (None, 0) => say(
                format!("  [在跑] {name}"),
                format!("  [running] {name}"),
                Color::Green,
            ),
            (None, errors) => say(
                format!(
                    "  [在跑] {name}：出过 {errors} 次错，没有停；最近一次是 {}",
                    row.last_error
                ),
                format!(
                    "  [running] {name}: errors so far: {errors}, still running; the latest was {}",
                    row.last_error
                ),
                Color::Yellow,
            ),
        });
    }
    for (name, owner) in hooks.overridden() {
        let owner = hooks.plugins()[owner].id();
        out.extend(say(
            format!("  /{name} 归 {owner}，原版的用 /minecraft:{name}"),
            format!("  /{name} belongs to {owner}, vanilla's is /minecraft:{name}"),
            Color::White,
        ));
    }
    for stray in hooks
        .report()
        .into_iter()
        .flat_map(|report| report.strays())
    {
        let words = stray.trouble.whole();
        out.extend(say(
            format!("  [不是插件] {}：{}", stray.file, words.zh),
            format!("  [no plugin] {}: {}", stray.file, words.en),
            Color::Yellow,
        ));
    }
    out
}

/// `/plugins`：管理员和控制台一行一个，写明状态和原因；其他人看到名字。
/// `/plugins`: a line each with state and reason for administrators and the console, just the names
/// for everyone else.
pub(super) fn list(r: &mut Region, source: PlayerId) {
    let Some(session) = r.plugins.as_ref().map(|local| local.session.clone()) else {
        return;
    };
    let hooks = &session.hooks;
    if source::level(r, source) >= ADMIN {
        let player = r
            .players
            .get(&source)
            .filter(|_| !console::is_console(source));
        let language = player.map(|player| player.client.language.clone());
        for (line, color) in lines(hooks, language.as_deref()) {
            success(r, source, Component::text(line).color(color), false);
        }
        return;
    }
    // 占了哪些原版命令的短名也写上。 / With the vanilla names each took over.
    let shown = hooks.plugins().iter().enumerate().map(|(index, plugin)| {
        let taken = hooks.overridden().filter(|&(_, owner)| owner == index);
        let taken: Vec<_> = taken.map(|(name, _)| format!("/{name}")).collect();
        match &taken[..] {
            [] => plugin.id().to_owned(),
            _ => format!("{} ({})", plugin.id(), taken.join(" ")),
        }
    });
    let ids: Vec<_> = shown.collect();
    let text = if ids.is_empty() {
        let player = r.players.get(&source);
        let words = Words {
            zh: "没有插件在跑".to_owned(),
            en: "No plugins are running".to_owned(),
        };
        words
            .for_language(player.map_or("", |player| &player.client.language))
            .to_owned()
    } else {
        ids.join(", ")
    };
    success(r, source, Component::text(text), false);
}

/// 有插件没装上或停用时，管理员进服收到一句。 / A line for joining administrators when plugins are in trouble.
pub(crate) fn remind(region: &mut Region, id: PlayerId, hooks: &HookTable) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    if player.permission_level < ADMIN {
        return;
    }
    let language = player.client.language.clone();
    let mut say = |zh: String, en: String| {
        let words = Words { zh, en };
        let content = Component::text(words.for_language(&language)).color(Color::Gold);
        crate::chat::send_system_message(region, id, &content, false);
    };
    if let Some(last) = crate::diagnostics::native::last_crash() {
        let (zh, en) = last.words();
        say(zh, en);
    }
    let rows = hooks.rows();
    let bad: Vec<_> = rows
        .iter()
        .filter(|row| matches!(row.standing, Standing::Stopped | Standing::NotLoaded))
        .map(|row| row.name.as_str())
        .collect();
    if !bad.is_empty() {
        say(
            format!(
                "有 {} 个插件没在工作：{}。输入 /plugins 看原因和怎么办",
                bad.len(),
                bad.join("、")
            ),
            format!(
                "Plugins not working: {}. Type /plugins for the reasons and what to do",
                bad.join(", ")
            ),
        );
    }
}

/// 运行中停用了一个，在线的管理员各收到一句。 / Tell every administrator online that one stopped.
pub(crate) fn announce(region: &mut Region, stopped: &[(String, Trouble)]) {
    let admins: Vec<_> = region
        .players
        .iter()
        .filter(|(_, player)| player.permission_level >= ADMIN)
        .map(|(id, player)| (*id, player.client.language.clone()))
        .collect();
    for (id, language) in admins {
        for (plugin, trouble) in stopped {
            let words = notice(plugin, trouble);
            let content = Component::text(words.for_language(&language)).color(Color::Red);
            crate::chat::send_system_message(region, id, &content, false);
        }
    }
}

pub(crate) fn notice(plugin: &str, trouble: &Trouble) -> Words {
    let words = trouble.whole();
    Words {
        zh: format!("插件 {plugin} 停了：{}", words.zh),
        en: format!("Plugin {plugin} stopped: {}", words.en),
    }
}
