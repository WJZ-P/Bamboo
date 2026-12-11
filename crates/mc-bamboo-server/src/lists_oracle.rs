//! 给对拍工具用的名单文件读写：和服务端启动、改名单时走同一套代码。只在 `oracle-samples`
//! feature 下编进来。
//!
//! Admin list file reading and writing for the comparison tool: the same code the server uses
//! at start-up and on list changes. Compiled only with the `oracle-samples` feature.

use std::path::Path;

use mc_bamboo_game::admin::{AdminChanges, AdminSnapshot};

use crate::lists::ListDirectory;

/// 把四份名单写进 `dir`，格式和条目顺序跟服务端写盘一样。
///
/// Write the four lists into `dir`, with the server's format and entry order.
pub fn write(dir: &Path, snapshot: &AdminSnapshot) {
    ListDirectory::at(dir).save(
        snapshot,
        AdminChanges {
            ops: true,
            player_bans: true,
            ip_bans: true,
            whitelist: true,
            using_whitelist: false,
        },
    );
}

/// 像开服时一样读 `dir` 里的四份名单。
///
/// Read the four lists in `dir` the way start-up does.
pub fn read(dir: &Path) -> AdminSnapshot {
    ListDirectory::at(dir).load()
}
