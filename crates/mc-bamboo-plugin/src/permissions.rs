//! 装载期间登记的权限策略。 / Permission policy registered during plugin loading.

use super::{CURRENT, abi, runtime::fault::traced};
use abi::Status;

pub(super) struct Provider {
    pub owner: usize,
    pub call: abi::PermissionProviderFn,
    pub user: u64,
}

/// 节点名区分大小写，不含空格和控制字符，最长 255 字节。命令能叫什么，节点就能叫什么，
/// `worldedit.//set`、`领地.创建` 都行。
///
/// Node names are case-sensitive, without spaces or control characters, up to 255 bytes. Whatever
/// a command can be called works here too: `worldedit.//set`, `领地.创建`.
pub fn valid_permission_key(key: &str) -> bool {
    (1..=255).contains(&key.len()) && !key.contains(|c: char| c.is_whitespace() || c.is_control())
}

pub(super) unsafe extern "C" fn permission_node(node: abi::Str, level: u8) -> Status {
    traced!(CURRENT.with_borrow_mut(|frame| {
        let Some(frame) = frame.as_mut().filter(|frame| frame.registrations.is_some()) else {
            return Status::NO_CONTEXT;
        };
        let Some(node) = (unsafe { node.as_str() }) else {
            return crate::fail!(INVALID, "the node is not valid UTF-8");
        };
        if !valid_permission_key(node) || level > 4 {
            let problem = "a node takes no spaces and 255 bytes at most, a level is 0-4";
            let plugin = frame.plugin.id();
            tracing::error!(plugin, node, level, problem, "permission node refused");
            return crate::fail!(INVALID, "node {node:?} with level {level}: {problem}");
        }
        match frame.permissions.entry(node.to_owned()) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(level);
            }
            std::collections::btree_map::Entry::Occupied(_) => {
                tracing::warn!(
                    plugin = frame.plugin.id(),
                    node,
                    "permission node already registered"
                );
            }
        }
        Status::OK
    }))
}

pub(super) unsafe extern "C" fn permission_provider(
    provider: Option<abi::PermissionProviderFn>,
    user: u64,
) -> Status {
    traced!(CURRENT.with_borrow_mut(|frame| {
        let Some(frame) = frame.as_mut().filter(|frame| frame.registrations.is_some()) else {
            return Status::NO_CONTEXT;
        };
        let Some(call) = provider else {
            return crate::fail!(INVALID, "there is no function to call");
        };
        if frame.provider_taken || frame.providing.is_some() {
            tracing::warn!(
                plugin = frame.plugin.id(),
                "permission provider already registered"
            );
            return crate::fail!(REFUSED, "another permission provider is already registered");
        }
        frame.providing = Some(Provider {
            owner: frame.index,
            call,
            user,
        });
        Status::OK
    }))
}
