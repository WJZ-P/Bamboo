//! 类型化的插件持久数据和回调内的物品副本。 / Typed persistent data and callback-scoped stack copies.
use crate::{
    Api, Status, abi,
    context::{bytes, read, result, with_bytes},
};
pub use mc_bamboo_nbt::Tag;
use mc_bamboo_nbt::{Accounter, DEFAULT_QUOTA, Reader, UNCOMPRESSED_QUOTA};
use std::{collections::BTreeMap, marker::PhantomData};

/// 带原始 NBT 类型的复合字段。 / Compound fields retaining their NBT types.
pub type Compound = Vec<(String, Tag)>;

pub(crate) fn unpack(bytes: &[u8]) -> Result<Tag, Status> {
    unpack_within(bytes, DEFAULT_QUOTA)
}
/// 整个实体的 NBT，上限和宿主一样是 100 MiB。 / A whole entity's NBT, up to 100 MiB like the host.
pub(crate) fn unpack_entity(bytes: &[u8]) -> Result<Tag, Status> {
    unpack_within(bytes, UNCOMPRESSED_QUOTA)
}
fn unpack_within(bytes: &[u8], quota: u64) -> Result<Tag, Status> {
    let mut r = Reader::new(bytes, Accounter::new(quota));
    let tag = r.tag().map_err(|_| Status::INVALID)?;
    if r.read() != bytes.len() {
        return Err(Status::INVALID);
    }
    Ok(tag)
}
/// 编成字节；存不下原样的值不提交，日志里写明是 `what` 的哪一项。
/// Encodes a value. One that would not be stored as given is not submitted, and the log names
/// the part of `what` that is at fault.
fn pack(api: Api, what: &str, tag: &Tag) -> Result<Vec<u8>, Status> {
    pack_within(api, what, tag, DEFAULT_QUOTA)
}
/// 同 [`unpack_entity`] 的上限。 / The limit of [`unpack_entity`].
pub(crate) fn pack_entity(api: Api, tag: &Tag) -> Result<Vec<u8>, Status> {
    pack_within(api, "the entity data", tag, UNCOMPRESSED_QUOTA)
}
fn pack_within(api: Api, what: &str, tag: &Tag, quota: u64) -> Result<Vec<u8>, Status> {
    let mut bytes = Vec::with_capacity(16);
    tag.write_network(&mut bytes);
    if !matches!(tag, Tag::String(_) | Tag::List(_) | Tag::Compound(_)) {
        return Ok(bytes);
    }
    // 存档字符串有长度上限；发现截断时让写入失败。
    // Detect string truncation before submitting the value.
    let mut reader = Reader::new(&bytes, Accounter::new(quota));
    let refused = match reader.tag() {
        Ok(decoded) => match changed(tag, &decoded) {
            None => return Ok(bytes),
            Some(at) => {
                format!(
                    "{what}{at} cannot be stored: a string or a key takes at most 65535 bytes, \
                     and a compound takes each key once"
                )
            }
        },
        Err(e) => format!("{what} cannot be stored: {e}"),
    };
    if let Some(log) = api.0.log {
        unsafe { log(abi::LOG_ERROR, abi::Str::borrowed(&refused)) };
    }
    Err(Status::INVALID)
}
/// 存一遍再读回来，哪一项变了，例如 `.effects[2].id`；没变是 `None`。
/// The item that changes when stored and read back, such as `.effects[2].id`, or `None`.
fn changed(a: &Tag, b: &Tag) -> Option<String> {
    let same = match (a, b) {
        // 负零读回来是正零。 / A negative zero reads back as a positive one.
        (Tag::Double(x), Tag::Double(y)) => x == y || x.to_bits() == y.to_bits(),
        (Tag::Float(x), Tag::Float(y)) => x == y || x.to_bits() == y.to_bits(),
        (Tag::Compound(x), Tag::Compound(y)) if x.len() == y.len() => {
            return x.iter().zip(y).find_map(|((k, a), (l, b))| {
                let rest = if k == l {
                    changed(a, b)?
                } else {
                    String::new()
                };
                // 键名太长时只留开头。 / Only the start of an overlong key.
                Some(format!(".{k:.64}{rest}"))
            });
        }
        (Tag::List(x), Tag::List(y)) if x.len() == y.len() => {
            return x
                .iter()
                .zip(y)
                .enumerate()
                .find_map(|(index, (a, b))| Some(format!("[{index}]{}", changed(a, b)?)));
        }
        _ => a == b,
    };
    (!same).then(String::new)
}

/// 能存成一项持久数据的值：整数、小数、文本、字节、数组、列表和复合。
/// A value that can be stored under a key: integers, floats, text, bytes, arrays, lists and
/// compounds.
pub trait PersistentValue: Sized {
    /// NBT 类型编号。 / NBT type identifier.
    const KIND: u8;
    /// 编为 NBT。 / Encode as NBT.
    fn to_tag(&self) -> Tag;
    /// 按声明的类型解码。 / Decode the declared type.
    fn from_tag(value: Tag) -> Result<Self, Status>;
}
macro_rules! value {
    ($typ:ty,$kind:literal,$tag:ident) => {
        impl PersistentValue for $typ {
            const KIND: u8 = $kind;
            fn to_tag(&self) -> Tag {
                Tag::$tag(self.clone())
            }
            fn from_tag(tag: Tag) -> Result<Self, Status> {
                if let Tag::$tag(value) = tag {
                    Ok(value)
                } else {
                    Err(Status::INVALID)
                }
            }
        }
    };
}
value!(i8, 1, Byte);
value!(i32, 3, Int);
value!(i64, 4, Long);
value!(f64, 6, Double);
value!(i16, 2, Short);
value!(f32, 5, Float);
value!(Vec<Tag>, 9, List);
value!(Vec<i32>, 11, IntArray);
value!(Vec<i64>, 12, LongArray);
value!(String, 8, String);
value!(Compound, 10, Compound);
impl PersistentValue for Vec<u8> {
    const KIND: u8 = 7;
    fn to_tag(&self) -> Tag {
        Tag::ByteArray(self.iter().map(|&b| b as i8).collect())
    }
    fn from_tag(tag: Tag) -> Result<Self, Status> {
        if let Tag::ByteArray(v) = tag {
            Ok(v.into_iter().map(|b| b as u8).collect())
        } else {
            Err(Status::INVALID)
        }
    }
}

/// 类型化键。宿主使用当前插件的名字空间。 / A typed key in the calling plugin's namespace.
pub struct PersistentKey<'a, T> {
    name: &'a str,
    ty: PhantomData<fn() -> T>,
}
impl<'a, T: PersistentValue> PersistentKey<'a, T> {
    /// 声明本插件的键。 / Declare a key for this plugin.
    pub const fn new(name: &'a str) -> Self {
        Self {
            name,
            ty: PhantomData,
        }
    }
    /// 读一项；存在但类型错误时返回 INVALID。 / Read a value with an exact type match.
    pub fn get(&self, api: Api, target: abi::DataTarget) -> Result<Option<T>, Status> {
        let f = api.0.persistent_get.ok_or(Status::TOO_OLD)?;
        let value = with_bytes(
            |out| unsafe { f(target, abi::Str::borrowed(self.name), T::KIND, out) },
            |bytes| T::from_tag(unpack(bytes)?),
        );
        match value {
            Ok(value) => Ok(Some(value)),
            Err(Status::NOT_FOUND) => Ok(None),
            Err(e) => Err(e),
        }
    }
    /// 写入一个值。 / Store a typed value.
    pub fn set(&self, api: Api, target: abi::DataTarget, value: &T) -> Result<(), Status> {
        let f = api.0.persistent_set.ok_or(Status::TOO_OLD)?;
        let data = pack(api, self.name, &value.to_tag())?;
        result(unsafe {
            f(
                target,
                abi::Str::borrowed(self.name),
                T::KIND,
                abi::Bytes::borrowed(&data),
            )
        })
    }
    /// 查询键是否存在。 / Test for presence.
    pub fn has(&self, api: Api, target: abi::DataTarget) -> Result<bool, Status> {
        let f = api.0.persistent_has.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(target, abi::Str::borrowed(self.name), out) }).map(|b| b != 0)
    }
    /// 移除一项。 / Remove a value.
    pub fn remove(&self, api: Api, target: abi::DataTarget) -> Result<(), Status> {
        let f = api.0.persistent_remove.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(target, abi::Str::borrowed(self.name)) })
    }
}
/// 当前回调内宿主持有的完整物品副本。 / A complete stack copy owned by the current callback.
#[derive(Clone, Copy)]
pub struct ItemCopy(pub(crate) abi::Handle);
impl Api {
    /// 打开 1–6 行只读箱子。物品在返回前复制，None 留空。返回窗口号。
    /// Open 1–6 read-only rows. Icons are copied before returning the window ID.
    pub fn open_chest(
        self,
        player: abi::Handle,
        title: &str,
        slots: &[Option<ItemCopy>],
        user: u64,
    ) -> Result<i32, Status> {
        let f = self.0.open_chest.ok_or(Status::TOO_OLD)?;
        if slots.len() > 54 {
            return Err(Status::INVALID);
        }
        let handles: Vec<_> = slots.iter().map(|item| item.map_or(0, |i| i.0)).collect();
        read(|out| unsafe {
            f(
                player,
                abi::Str::borrowed(title),
                handles.as_ptr(),
                handles.len() as u32,
                user,
                out,
            )
        })
    }
    /// 仅本插件的当前窗口返回 user。 / Get the token of this plugin's current window.
    pub fn chest_user(self, player: abi::Handle, container: i32) -> Result<u64, Status> {
        let f = self.0.chest_user.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(player, container, out) })
    }
    /// 在本窗口 InventoryClick 内请求关闭，可选一条玩家命令。事件被取消时不执行。
    /// Resolve a click with an optional player command, unless the event is vetoed.
    pub fn finish_chest(
        self,
        player: abi::Handle,
        container: i32,
        command: &str,
    ) -> Result<(), Status> {
        let f = self.0.finish_chest.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, container, abi::Str::borrowed(command)) })
    }
    /// 按名字排序列出本插件的全名键。 / List this plugin's qualified keys in name order.
    pub fn persistent_keys(self, target: abi::DataTarget) -> Result<Vec<String>, Status> {
        let f = self.0.persistent_keys.ok_or(Status::TOO_OLD)?;
        serde_json::from_slice(&bytes(|out| unsafe { f(target, out) })?)
            .map_err(|_| Status::INVALID)
    }
    /// 取一格的副本。玩家：0–35 背包、36–39 靴裤甲盔、40 副手，手里那件用 98，末影箱 200–226。
    /// 实体用原版命令的槽号：手 98–99、靴到盔 100–103、身体 105、鞍 106，掉落物和展示框是 0。
    /// Copy one slot. Players: 0–35 inventory, 36–39 boots to helmet, 40 off hand, 98 for the
    /// item in hand, 200–226 the ender chest. Entities use the official command ids: hands
    /// 98–99, feet to head 100–103, body 105, saddle 106, and 0 for ground items and frames.
    pub fn copy_slot(self, target: abi::DataTarget, slot: i32) -> Result<ItemCopy, Status> {
        let f = self.0.item_from_slot.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(target, slot, out) }).map(ItemCopy)
    }
    /// 覆盖一格，槽号同 [`Self::copy_slot`]。 / Replace one slot, numbered as in [`Self::copy_slot`].
    pub fn write_slot(
        self,
        target: abi::DataTarget,
        slot: i32,
        item: ItemCopy,
    ) -> Result<(), Status> {
        let f = self.0.item_to_slot.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(target, slot, item.0) })
    }
    /// 从种类和数量创建物品。 / Create a stack with default components.
    pub fn new_item(self, id: i32, count: i32) -> Result<ItemCopy, Status> {
        let f = self.0.item_new.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(abi::Item { id, count }, out) }).map(ItemCopy)
    }
    /// 用物品存档 codec 恢复副本。 / Decode archived bytes into a new stack.
    pub fn decode_item(self, data: &[u8]) -> Result<ItemCopy, Status> {
        let f = self.0.item_decode.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(abi::Bytes::borrowed(data), out) }).map(ItemCopy)
    }
}
impl ItemCopy {
    /// 物品持久数据的目标。 / Target for this stack's persistent data.
    pub fn target(self) -> abi::DataTarget {
        abi::DataTarget {
            kind: abi::DATA_ITEM,
            owner: self.0,
            ..Default::default()
        }
    }
    /// 读取物品编号和数量。 / Read item kind and count.
    pub fn info(self, api: Api) -> Result<abi::Item, Status> {
        let f = api.0.item_info.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(self.0, out) })
    }
    /// 修改数量。 / Change the copy's count.
    pub fn set_count(self, api: Api, count: i32) -> Result<(), Status> {
        let f = api.0.item_count.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(self.0, count) })
    }
    /// 走官方物品存档格式。 / Encode through the item archive codec.
    pub fn encode(self, api: Api) -> Result<Vec<u8>, Status> {
        let f = api.0.item_encode.ok_or(Status::TOO_OLD)?;
        bytes(|out| unsafe { f(self.0, out) })
    }
    fn get(self, api: Api, name: &str) -> Result<Vec<u8>, Status> {
        let f = api.0.item_component.ok_or(Status::TOO_OLD)?;
        bytes(|out| unsafe { f(self.0, abi::Str::borrowed(name), out) })
    }
    fn set(self, api: Api, name: &str, data: &[u8]) -> Result<(), Status> {
        let f = api.0.set_item_component.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(self.0, abi::Str::borrowed(name), abi::Bytes::borrowed(data)) })
    }
    /// 清除组件，包括默认值。 / Remove a component, including its default.
    pub fn remove_component(self, api: Api, name: &str) -> Result<(), Status> {
        self.set(api, name, &[])
    }
    /// 按注册名读非文本组件的存档 NBT。 / Read a non-text component as archive NBT.
    pub fn component(self, api: Api, name: &str) -> Result<Tag, Status> {
        unpack(&self.get(api, name)?)
    }
    /// 按注册名写非文本组件的存档 NBT。 / Write a non-text component using its archive codec.
    pub fn set_component(self, api: Api, name: &str, value: &Tag) -> Result<(), Status> {
        self.set(api, name, &pack(api, name, value)?)
    }
    /// 读取名称的 JSON 文本。 / Read the JSON name.
    pub fn custom_name(self, api: Api) -> Result<String, Status> {
        String::from_utf8(self.get(api, "custom_name")?).map_err(|_| Status::INVALID)
    }
    /// 设置 JSON 名称。 / Set a JSON name.
    pub fn set_custom_name(self, api: Api, json: &str) -> Result<(), Status> {
        if json.is_empty() {
            return Err(Status::INVALID);
        }
        self.set(api, "custom_name", json.as_bytes())
    }
    /// 读取描述的 JSON 文本数组。 / Read lore as a JSON component array.
    pub fn lore(self, api: Api) -> Result<String, Status> {
        String::from_utf8(self.get(api, "lore")?).map_err(|_| Status::INVALID)
    }
    /// 设置描述的 JSON 文本数组。 / Set lore from a JSON component array.
    pub fn set_lore(self, api: Api, json: &str) -> Result<(), Status> {
        if json.is_empty() {
            return Err(Status::INVALID);
        }
        self.set(api, "lore", json.as_bytes())
    }
    /// 读取自定义数据。 / Read custom data.
    pub fn custom_data(self, api: Api) -> Result<Compound, Status> {
        Compound::from_tag(self.component(api, "custom_data")?)
    }
    /// 设置自定义数据。 / Set custom data.
    pub fn set_custom_data(self, api: Api, fields: Compound) -> Result<(), Status> {
        self.set_component(api, "custom_data", &Tag::Compound(fields))
    }
    /// 读取附魔名称和等级。 / Read enchantment names and levels.
    pub fn enchantments(self, api: Api) -> Result<BTreeMap<String, i32>, Status> {
        Compound::from_tag(self.component(api, "enchantments")?)?
            .into_iter()
            .map(|(k, v)| Ok((k, i32::from_tag(v)?)))
            .collect()
    }
    /// 设置附魔名称和等级。 / Write enchantment names and levels.
    pub fn set_enchantments(self, api: Api, levels: BTreeMap<String, i32>) -> Result<(), Status> {
        self.set_component(
            api,
            "enchantments",
            &Tag::Compound(levels.into_iter().map(|(k, v)| (k, Tag::Int(v))).collect()),
        )
    }
    /// 读取耐久损耗。 / Read damage.
    pub fn damage(self, api: Api) -> Result<i32, Status> {
        i32::from_tag(self.component(api, "damage")?)
    }
    /// 设置耐久损耗。 / Set damage.
    pub fn set_damage(self, api: Api, damage: i32) -> Result<(), Status> {
        self.set_component(api, "damage", &Tag::Int(damage))
    }
}

/// One compare-and-set operation. None denotes an empty slot.
#[derive(Clone, Copy)]
pub struct SlotEdit {
    /// Player inventory 0–35 or a chest/barrel half 0–26.
    pub slot: i32,
    /// Exact prior stack, including count and components.
    pub expected: Option<ItemCopy>,
    /// Complete new stack.
    pub replacement: Option<ItemCopy>,
}

impl Api {
    /// Compare complete stack copies, optionally ignoring count.
    pub fn item_matches(
        self,
        a: ItemCopy,
        b: ItemCopy,
        ignore_count: bool,
    ) -> Result<bool, Status> {
        let f = self.0.item_matches.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(a.0, b.0, ignore_count.into(), out) }).map(|v| v != 0)
    }
    /// Commit all edits together. None means committed. Some(slot) means
    /// that slot conflicted and no slot was changed.
    pub fn commit_slots(
        self,
        target: abi::DataTarget,
        edits: &[SlotEdit],
    ) -> Result<Option<i32>, Status> {
        if !(1..=41).contains(&edits.len()) {
            return Err(Status::INVALID);
        }
        let f = self.0.commit_slots.ok_or(Status::TOO_OLD)?;
        let edits: Vec<_> = edits
            .iter()
            .map(|e| abi::SlotEdit {
                slot: e.slot,
                expected: e.expected.map_or(0, |i| i.0),
                replacement: e.replacement.map_or(0, |i| i.0),
            })
            .collect();
        read(|out| unsafe { f(target, edits.as_ptr(), edits.len() as u32, out) })
            .map(|slot| (slot >= 0).then_some(slot))
    }
}
