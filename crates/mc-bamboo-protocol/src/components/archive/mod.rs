//! 物品组件和物品堆的存档（NBT）编解码器。
//!
//! 和父模块里的网络编解码器是同一个类型系统，区别只在序列化格式：
//!
//! - 官方用 `NbtOps` 把值编成 NBT，用 `HashOps` 算组件哈希，两个 `DynamicOps` 对
//!   布尔和数值的表示不一样，所以中间加了一层 [`dynamic::Dyn`] 同时支持两种输出；
//! - 官方 `Codec` 的三种可选字段写法在编码时行为不同，[`write::Fields`] 各给一个方法；
//! - 解码要按 `NbtOps` 的宽松规则接受任意数值标签，[`read`] 集中处理。
//!
//! Persistent codecs for item components and item stacks.
//!
//! The types are the ones the network codecs already use. `NbtOps` and `HashOps`
//! represent booleans differently, so a value is built as [`dynamic::Dyn`] and then
//! either turned into NBT or hashed with CRC32C. Optional fields follow the three
//! DataFixerUpper shapes, and numbers are accepted from any numeric tag.

use mc_bamboo_nbt::Tag;

pub mod components;
pub mod dynamic;
pub mod read;
mod records;
pub(crate) use records::{decode_exact_components, encode_exact};
pub mod slots;
pub mod stack;
pub mod text;
pub mod write;

pub use dynamic::Dyn;
pub use read::{Error, Result};

/// 官方 `ResolvableProfile.CODEC`。文本里的玩家头和档案组件都走这一份。
///
/// `ResolvableProfile.CODEC`, shared by player-head text and profile components.
pub fn decode_profile_tag(tag: &Tag) -> Result<crate::components::value::ResolvableProfile> {
    records::decode_profile(tag)
}

/// 将外观档案写成官方存档格式。 / Encode an appearance profile for storage.
pub fn encode_profile_tag(profile: &crate::components::value::ResolvableProfile) -> Result<Tag> {
    Ok(records::encode_profile(profile, 0)?.to_tag())
}
