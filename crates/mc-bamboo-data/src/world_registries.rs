//! 内置世界注册表的配置帧，运行时共享生成好的字节。
//! Configuration frames shared by worlds using the core registry definitions.

/// 确认全部已知包的 32 个注册表帧。
/// The 32 registry frames for an exact known-pack reply.
pub const CORE_CONFIRMED: &[u8] = include_bytes!("generated/registry_confirmed.bin");

/// 其余回执的 32 个注册表帧，每条定义包含完整的网络 NBT。
/// The 32 registry frames with all network NBT for other replies.
pub const CORE_FULL: &[u8] = include_bytes!("generated/registry_full.bin");
