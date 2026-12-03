//! 内置世界注册表的配置帧，运行时共享生成好的字节。
//! Configuration frames shared by worlds using the core registry definitions.

#[path = "generated/world_registry_files.rs"]
mod sources;
pub use sources::{CORE_FILES, CORE_TABLES};

/// 注册表所有条目绑定之后的校验规则。
/// Validation applied after all registry holders have been bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Validator {
    /// 无额外的整表约束。
    /// No additional table-wide constraint.
    None,
    /// 至少需要一个条目。
    /// At least one element must be present.
    NonEmpty,
    /// 同一时钟的时间标记名称必须唯一。
    /// Marker names must be unique within a clock.
    Timeline,
}

/// 开世界时参加加载的一张核心表。
/// A core registry participating in world loading.
pub struct CoreTable {
    /// 完整注册表键。
    /// Qualified registry key.
    pub name: &'static str,
    /// 解码和绑定之后的校验。
    /// Validation following decoding and binding.
    pub validator: Validator,
    /// 数字 ID 顺序的核心条目，维度层来自正常世界预设的 bake。
    /// Core keys in numeric order, including the baked normal dimension stems.
    pub keys: &'static [&'static str],
}

/// 确认全部已知包的 32 个注册表帧。
/// The 32 registry frames for an exact known-pack reply.
pub const CORE_CONFIRMED: &[u8] = include_bytes!("generated/registry_confirmed.bin");

/// 其余回执的 32 个注册表帧，每条定义包含完整的网络 NBT。
/// The 32 registry frames with all network NBT for other replies.
pub const CORE_FULL: &[u8] = include_bytes!("generated/registry_full.bin");

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registries::SYNCED_REGISTRIES;

    #[test]
    fn core_files_register_in_world_order_and_stems_come_from_the_preset() {
        assert_eq!(CORE_TABLES.len(), 52);
        assert_eq!(CORE_FILES.len(), 1995);
        for table in CORE_TABLES {
            let path = table.name.strip_prefix("minecraft:").unwrap();
            let prefix = format!("minecraft/{path}/");
            let mut keys: Vec<_> = CORE_FILES
                .iter()
                .filter_map(|(key, _)| key.strip_prefix(&prefix))
                .collect();
            keys.sort_unstable();
            if path == "dimension" {
                assert!(keys.is_empty());
                assert_eq!(
                    table.keys,
                    [
                        "minecraft:overworld",
                        "minecraft:the_nether",
                        "minecraft:the_end"
                    ]
                );
            } else {
                let ids: Vec<_> = keys
                    .iter()
                    .map(|file| format!("minecraft:{}", file.strip_suffix(".json").unwrap()))
                    .collect();
                assert_eq!(ids, table.keys, "{}", table.name);
            }
        }
        for synced in SYNCED_REGISTRIES {
            let world = CORE_TABLES
                .iter()
                .find(|table| table.name == synced.name)
                .unwrap();
            assert_eq!(world.keys, synced.entries, "{}", synced.name);
        }
    }
}
