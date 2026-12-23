//! 装载期间登记的权限策略。 / Permission policy registered during plugin loading.

use super::{CURRENT, abi, runtime::fault::traced};
use abi::Status;

pub(super) struct Provider {
    pub owner: usize,
    pub call: abi::PermissionProviderFn,
    pub user: u64,
}

/// 节点名是区分大小写的 ASCII 标识，可使用点号和命名空间分隔符。
/// Node names are case-sensitive ASCII identifiers with dots and namespace separators.
pub fn valid_permission_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 255
        && key
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.' | b':'))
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
            return crate::fail!(
                INVALID,
                "node {node:?} with level {level}: nodes are 1-255 ASCII letters, digits, '_', '-', '.' or ':', levels 0-4"
            );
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
