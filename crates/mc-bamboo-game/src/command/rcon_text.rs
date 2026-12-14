//! 按专用服务端的语言表展开远程控制台文本。
//! Resolve remote console components using the dedicated server language.

use mc_bamboo_nbt::Tag;
pub(crate) use mc_bamboo_protocol::text::append_until;

/// 见 [`mc_bamboo_protocol::text::append_string`]。 / See that function.
pub(crate) fn append(tag: &Tag, out: &mut String) {
    mc_bamboo_protocol::text::append_string(tag, out);
}
