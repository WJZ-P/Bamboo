//! 命令改了设置、规则、世界或者名单时，给大事记留一句，写明是谁。
//!
//! 只记人发的：玩家和控制台（远程控制台也算）。命令方块和函数每刻都可能改一遍时间、天气，会把
//! 大事记淹掉，不记。当场就记，不经过写名单的那条线程：它在等磁盘时，被封的人「离开」会排到
//! 「封禁」前面。记的只是内存里的一条，世界线程不碰文件。
//!
//! A line for the timeline, with who did it, whenever a command changes a setting, a rule, the
//! world or an admin list.
//!
//! Only what people send counts: players and the console, the remote one included. Command blocks
//! and functions may set time or weather every tick and would drown the timeline. It is noted at
//! once rather than by the thread that writes the lists: while that waits for the disk, a banned
//! player's leaving would come before the ban. Only memory is involved; the world thread touches
//! no file.

use super::{console, feedback};
use crate::{
    admin::{NameAndId, Note, Noted, NotedArea},
    global::Global,
    inbound::PlayerId,
    management::roster::List,
    region::Region,
};

/// 要不要记，要的话是谁。`Some(None)` 是控制台。
/// Whether to note it and who it was; `Some(None)` is the console.
fn who(global: &Global, region: &Region, source: PlayerId) -> Option<Option<NameAndId>> {
    if global.is_shadow() || feedback::is_silent() || global.notes.is_none() {
        return None;
    }
    if console::is_console(source) {
        return Some(None);
    }
    region.players.get(&source).map(|player| {
        Some(NameAndId {
            uuid: player.uuid,
            name: player.name.clone(),
        })
    })
}

fn put(global: &Global, by: Option<NameAndId>, what: Noted) {
    if let Some(notes) = &global.notes {
        notes(Note { by, what });
    }
}

/// 改了一个值；前后一样的不记。 / A value changed; nothing is noted when it did not.
pub(crate) fn changed(
    global: &Global,
    region: &Region,
    source: PlayerId,
    area: NotedArea,
    what: &'static str,
    from: impl ToString,
    to: impl ToString,
) {
    let Some(by) = who(global, region, source) else {
        return;
    };
    let (from, to) = (from.to_string(), to.to_string());
    if from != to {
        put(
            global,
            by,
            Noted::Changed {
                area,
                what,
                from,
                to,
            },
        );
    }
}

/// 名单上加了、去了一个人。 / Someone was put on a list or taken off it.
pub(crate) fn roster(
    global: &Global,
    region: &Region,
    source: PlayerId,
    list: List,
    add: bool,
    name: &str,
) {
    if let Some(by) = who(global, region, source) {
        let name = name.to_owned();
        put(global, by, Noted::Roster { list, add, name });
    }
}
