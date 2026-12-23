//! 插件存在对象身上的数据：玩家、实体、区块、方块实体和物品的存档里各有一个复合标签，键是
//! `<插件编号>:<名字>`。这里是在那个复合标签里就地找、就地改，不整份复制。
//!
//! Data plugins keep on an object: the save of a player, entity, chunk, block entity or item holds
//! one compound keyed `<plugin id>:<name>`. Lookups and edits happen in place here, never on a copy
//! of the whole compound.
use mc_bamboo_nbt::Tag;

use crate::abi::Status;

/// 所有插件在一个对象上的字段。 / Every plugin's fields on one object.
pub type Fields = Vec<(String, Tag)>;
/// 借看字段。 / A look at the fields.
pub type Look<'a> = dyn FnMut(&[(String, Tag)]) -> Result<(), Status> + 'a;
/// 就地改字段，返回有没有改；报错时不能留下改动。
/// An edit in place, returning whether anything changed; on an error nothing may have.
pub type Edit<'a> = dyn FnMut(&mut Fields) -> Result<bool, Status> + 'a;

/// 一个插件在一个玩家、实体、方块实体或一件物品上最多存多少，按官方 NBT 配额记账。物品要整个
/// 发给客户端，客户端超过 2 MiB 就断线，所以留一半余地。
///
/// How much one plugin may keep on a player, entity, block entity or item, counted as the vanilla
/// NBT quota does. Items go to clients whole and a client disconnects past 2 MiB, so this leaves
/// half of that free.
pub const OBJECT_ROOM: u64 = 1 << 20;
/// 一个插件在一个区块上最多存多少。区块在世界线程上编码，再大存盘时就会顿一下。
///
/// How much one plugin may keep on a chunk. Chunks are encoded on the world thread, where more
/// would make saving stutter.
pub const CHUNK_ROOM: u64 = 4 << 20;
/// 插件写进存档的值最多嵌套几层。官方读档到 512 层就放弃整个区块或玩家，这里给外面包的几层留够。
///
/// Nesting allowed in values plugins put into saves. Vanilla gives up on the whole chunk or player
/// at 512 levels, so this leaves plenty for what goes around them.
pub const VALUE_DEPTH: u32 = 448;

/// 看 `root` 里名叫 `name` 的那份字段，没有就当空的。
///
/// Look at the fields under `name` in `root`; missing ones count as empty.
pub fn look_in(root: &[(String, Tag)], name: &str, look: &mut Look<'_>) -> Result<(), Status> {
    match root.iter().find(|(key, _)| key == name) {
        Some((_, Tag::Compound(fields))) => look(fields),
        Some(_) => Err(Status::INVALID),
        None => look(&[]),
    }
}

/// 就地改 `root` 里名叫 `name` 的那份字段；没有就新建，改空了整项去掉。
///
/// Edit the fields under `name` in `root` in place, creating them when missing and dropping the
/// entry once it is empty.
pub fn edit_in(root: &mut Fields, name: &str, edit: &mut Edit<'_>) -> Result<bool, Status> {
    let Some(at) = root.iter().position(|(key, _)| key == name) else {
        let mut fields = Fields::new();
        let changed = edit(&mut fields)?;
        if !fields.is_empty() {
            root.push((name.to_owned(), Tag::Compound(fields)));
        }
        return Ok(changed);
    };
    let Tag::Compound(fields) = &mut root[at].1 else {
        return Err(Status::INVALID);
    };
    let changed = edit(fields)?;
    if fields.is_empty() {
        root.remove(at);
    }
    Ok(changed)
}

/// 一个插件自己的键。 / A key of one plugin.
#[derive(Clone, Copy)]
pub(crate) struct Key<'a> {
    id: &'a str,
    path: &'a str,
}

impl<'a> Key<'a> {
    /// `name` 可以带自己的编号，不能带别人的。
    /// `name` may carry the plugin's own id, but not another's.
    pub(crate) fn new(id: &'a str, name: &'a str) -> Result<Self, Status> {
        let path = match name.split_once(':') {
            Some((namespace, path)) if namespace == id => path,
            Some((namespace, _)) => {
                return Err(crate::fail!(
                    INVALID,
                    "the key belongs to {namespace:.64}, not to this plugin"
                ));
            }
            None => name,
        };
        if path.is_empty()
            || path.len() + id.len() + 1 > u16::MAX as usize
            || !path
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"/._-".contains(&c))
        {
            return Err(crate::fail!(
                INVALID,
                "{path:.64} is not a key: lowercase letters, digits, '/', '.', '_' and '-'"
            ));
        }
        Ok(Self { id, path })
    }

    fn is(self, key: &str) -> bool {
        in_namespace(key, self.id) == Some(self.path)
    }

    pub(crate) fn find(self, fields: &[(String, Tag)]) -> Option<&Tag> {
        fields
            .iter()
            .find(|(key, _)| self.is(key))
            .map(|(_, value)| value)
    }

    /// 放进新值。这个插件的总量在变大、又超过 `room` 时拒绝；从前存得更多的还能读、能改小。
    ///
    /// Put a new value. Refused when it makes this plugin's total grow past `room`; what was
    /// already there beyond that stays readable and can shrink.
    pub(crate) fn put(self, fields: &mut Fields, value: Tag, room: u64) -> Result<bool, Status> {
        let at = fields.iter().position(|(key, _)| self.is(key));
        let before = match at {
            Some(at) if fields[at].1 == value => return Ok(false),
            Some(at) => fields[at].1.quota_used(),
            None => 0,
        };
        let after = value.quota_used();
        if after > before {
            let total: u64 = fields
                .iter()
                .filter(|(key, _)| in_namespace(key, self.id).is_some())
                .map(|(key, value)| Tag::entry_quota(key) + value.quota_used())
                .sum();
            if total - before + after > room {
                return Err(crate::fail!(
                    REFUSED,
                    "with {} more bytes this plugin would keep over {room} on this object",
                    after - before
                ));
            }
        }
        match at {
            Some(at) => fields[at].1 = value,
            None => fields.push((format!("{}:{}", self.id, self.path), value)),
        }
        Ok(true)
    }

    pub(crate) fn remove(self, fields: &mut Fields) -> bool {
        let at = fields.iter().position(|(key, _)| self.is(key));
        at.inspect(|&at| drop(fields.remove(at))).is_some()
    }
}

/// 键属于插件 `id` 时，冒号后面的那部分。
/// The part after the colon when the key belongs to plugin `id`.
pub(crate) fn in_namespace<'a>(key: &'a str, id: &str) -> Option<&'a str> {
    key.strip_prefix(id)?.strip_prefix(':')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(name: &str) -> Key<'_> {
        Key::new("shop", name).unwrap()
    }

    #[test]
    fn a_plugin_only_sees_and_counts_its_own_keys() {
        let mut fields: Fields = vec![
            ("shopping:gold".into(), Tag::Int(1)),
            ("other:big".into(), Tag::ByteArray(vec![0; 4096])),
        ];
        assert!(key("gold").find(&fields).is_none());
        assert_eq!(key("gold").put(&mut fields, Tag::Int(7), 200), Ok(true));
        assert_eq!(key("shop:gold").find(&fields), Some(&Tag::Int(7)));
        assert_eq!(fields[2].0, "shop:gold");
        // 一样的值不算改动。 / The same value changes nothing.
        assert_eq!(key("gold").put(&mut fields, Tag::Int(7), 0), Ok(false));
        assert!(key("gold").remove(&mut fields));
        assert!(!key("gold").remove(&mut fields));
        assert_eq!(fields.len(), 2);
        for bad in ["", "other:gold", "Gold", "a b", "shop:"] {
            assert!(Key::new("shop", bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_full_object_refuses_growth_but_still_shrinks() {
        let room = 1000;
        let bytes = |len| Tag::ByteArray(vec![1; len]);
        let mut fields = Fields::new();
        assert_eq!(key("a").put(&mut fields, bytes(700), room), Ok(true));
        assert_eq!(
            key("b").put(&mut fields, bytes(300), room),
            Err(Status::REFUSED)
        );
        assert_eq!(fields.len(), 1);
        assert_eq!(key("b").put(&mut fields, Tag::Long(1), room), Ok(true));
        // 从别处带来的数据已经超了：改小、改成一样大都行，变大不行。
        // Data brought in from elsewhere is already past it: smaller and equal fit, larger not.
        fields.push(("shop:old".into(), bytes(5000)));
        assert_eq!(key("old").put(&mut fields, bytes(4000), room), Ok(true));
        assert_eq!(key("b").put(&mut fields, Tag::Long(2), room), Ok(true));
        assert_eq!(
            key("old").put(&mut fields, bytes(4001), room),
            Err(Status::REFUSED)
        );
        assert_eq!(key("old").find(&fields), Some(&bytes(4000)));
    }

    #[test]
    fn an_emptied_compound_leaves_the_save() {
        let mut root: Fields = vec![("kept".into(), Tag::Int(1))];
        let mut put = |fields: &mut Fields| key("gold").put(fields, Tag::Int(7), 1000);
        assert_eq!(edit_in(&mut root, "Values", &mut put), Ok(true));
        assert_eq!(root.len(), 2);
        let mut seen = None;
        look_in(&root, "Values", &mut |fields| {
            seen = key("gold").find(fields).cloned();
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, Some(Tag::Int(7)));
        let mut take = |fields: &mut Fields| Ok(key("gold").remove(fields));
        assert_eq!(edit_in(&mut root, "Values", &mut take), Ok(true));
        assert_eq!(edit_in(&mut root, "Values", &mut take), Ok(false));
        assert_eq!(root.len(), 1);
        assert_eq!(edit_in(&mut root, "kept", &mut take), Err(Status::INVALID));
    }
}
