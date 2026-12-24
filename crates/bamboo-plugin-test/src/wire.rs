//! 读服务端发给客户端的包。读不下去就返回空，由调用方当成原始包。
//! Reads packets sent to clients. `None` when a body does not parse; callers keep it raw.

use crate::{Text, state::Stack};
use mc_bamboo_nbt::{Accounter, DEFAULT_QUOTA, Tag, json::tag_to_json};
use mc_bamboo_protocol::{
    codec::{DecodeError, Reader},
    components::{ComponentPatch, archive::stack::encode_stack, cursor::Cursor},
};
use serde_json::Value;

#[derive(Clone, Copy)]
pub(crate) struct Wire<'a>(pub(crate) &'a [u8]);

impl<'a> Wire<'a> {
    pub(crate) fn get<T>(
        &mut self,
        read: impl FnOnce(&mut Reader<'a>) -> Result<T, DecodeError>,
    ) -> Option<T> {
        let mut reader = Reader::new(self.0);
        let value = read(&mut reader).ok()?;
        self.0 = reader.rest();
        Some(value)
    }

    pub(crate) fn varint(&mut self) -> Option<i32> {
        self.get(Reader::varint)
    }

    pub(crate) fn byte(&mut self) -> Option<u8> {
        self.get(Reader::u8)
    }

    pub(crate) fn bool(&mut self) -> Option<bool> {
        self.get(Reader::bool)
    }

    pub(crate) fn float(&mut self) -> Option<f32> {
        self.get(Reader::f32)
    }

    pub(crate) fn vector(&mut self) -> Option<[f64; 3]> {
        self.get(|r| Ok([r.f64()?, r.f64()?, r.f64()?]))
    }

    pub(crate) fn string(&mut self) -> Option<String> {
        self.get(|r| r.string(262_144)).map(str::to_owned)
    }

    pub(crate) fn uuid(&mut self) -> Option<uuid::Uuid> {
        self.get(Reader::uuid)
    }

    pub(crate) fn json(&mut self) -> Option<Value> {
        let mut reader = mc_bamboo_nbt::Reader::new(self.0, Accounter::new(DEFAULT_QUOTA));
        let tag = reader.any_tag().ok()??;
        self.0 = &self.0[reader.read()..];
        let value = tag_to_json(&tag);
        tag.release();
        Some(value)
    }

    pub(crate) fn text(&mut self) -> Option<Text> {
        self.json().map(Text::new)
    }

    /// 前面带一个「有没有」的字节。 / Preceded by a presence byte.
    pub(crate) fn optional<T>(
        &mut self,
        read: impl FnOnce(&mut Self) -> Option<T>,
    ) -> Option<Option<T>> {
        if self.bool()? {
            read(self).map(Some)
        } else {
            Some(None)
        }
    }

    pub(crate) fn list<T>(
        &mut self,
        mut read: impl FnMut(&mut Self) -> Option<T>,
    ) -> Option<Vec<T>> {
        (0..self.varint()?).map(|_| read(self)).collect()
    }

    pub(crate) fn stack(&mut self) -> Option<Option<Stack>> {
        let count = self.varint()?;
        if count == 0 {
            return Some(None);
        }
        let item = self.varint()?;
        let mut cursor = Cursor::new(self.0);
        let patch = ComponentPatch::read(&mut cursor).ok()?;
        self.0 = cursor.remaining();
        let components = encode_stack(item, count, &patch)
            .ok()
            .map(|encoded| tag_to_json(&encoded.to_tag())["components"].take());
        Some(Some(Stack {
            name: mc_bamboo_data::items::ITEMS
                .get(usize::try_from(item).ok()?)?
                .name,
            count,
            components: components.unwrap_or_default(),
        }))
    }
}

/// 组件的 JSON 压成客户端看到的字。 / The words a client shows for a component.
pub(crate) fn plain(value: &Value) -> String {
    let tag = mc_bamboo_nbt::json::json_to_tag(value);
    let mut out = String::new();
    mc_bamboo_protocol::text::append_string(&tag, &mut out);
    tag.release();
    out
}

/// 翻译组件的 JSON。 / JSON of a translatable component.
pub(crate) fn translated(key: &str, with: Vec<Value>) -> Value {
    serde_json::json!({ "translate": key, "with": with })
}

/// JSON 换回标签。 / JSON back to a tag.
pub(crate) fn tag(value: &Value) -> Tag {
    mc_bamboo_nbt::json::json_to_tag(value)
}
