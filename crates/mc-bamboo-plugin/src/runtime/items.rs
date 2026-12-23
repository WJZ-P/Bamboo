//! 回调内的完整物品副本和持久数据入口。 / Callback-owned stacks and persistent fields.
use super::{
    Active, Context, Lease, abi, bytes_out, fault::early, fault::no_context, fault::traced, frame,
    output,
};
use crate::fields::{self, Key};
use abi::{DataTarget, Handle, Status};
use mc_bamboo_data::{items, registries::data_component_type as kinds};
use mc_bamboo_nbt::{Accounter, DEFAULT_QUOTA, Reader, Tag};
use mc_bamboo_protocol::{
    components::{
        ComponentValue, PatchEntry,
        archive::{components, read, stack},
        cursor::Registry,
        defaults,
        validate::validate_stack,
    },
    item::ItemStack,
};
use std::{
    borrow::Cow,
    collections::BTreeMap,
    sync::atomic::{AtomicU64, Ordering},
};

#[cold]
fn gone(handle: Handle) -> Status {
    crate::fail!(
        NO_CONTEXT,
        "item {handle} does not belong to this callback; items end with the callback they came from"
    )
}

type Result<T> = std::result::Result<T, Status>;

#[derive(Default)]
pub(super) struct ItemCopies(BTreeMap<Handle, ItemStack>);
impl ItemCopies {
    pub(super) fn add(&mut self, value: ItemStack) -> Result<Handle> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let handle = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
            .map_err(|_| Status::UNAVAILABLE)?;
        self.0.insert(handle, value);
        Ok(handle)
    }

    pub(super) fn item(&mut self, handle: Handle) -> Result<&mut ItemStack> {
        self.0.get_mut(&handle).ok_or_else(|| gone(handle))
    }
}

pub(super) fn access<T>(
    f: impl FnOnce(&Active<'_>, &mut dyn Context, &mut ItemCopies) -> Result<T>,
) -> Result<T> {
    frame(|s| {
        let frame = s.ok_or(Status::NO_CONTEXT)?;
        if !frame.world || frame.lease.is_some_and(Lease::revoked) {
            return Err(no_context(frame));
        }
        let mut ctx = (frame.context.try_borrow_mut()).map_err(|_| no_context(frame))?;
        let mut items = (frame.items.try_borrow_mut()).map_err(|_| no_context(frame))?;
        f(frame, *ctx, &mut items)
    })
}
/// 先看给没给结果的位置，再做事。 / Check for a place to put the result before doing anything.
unsafe fn fill<T>(
    out: *mut T,
    f: impl FnOnce(&Active<'_>, &mut dyn Context, &mut ItemCopies) -> Result<T>,
) -> Status {
    if out.is_null() {
        return super::no_output();
    }
    unsafe { output(out, access(f)) }
}
pub(super) fn status(r: Result<()>) -> Status {
    r.err().unwrap_or(Status::OK)
}

fn text<'a>(name: abi::Str) -> Result<&'a str> {
    unsafe { name.as_str() }.ok_or_else(|| crate::fail!(INVALID, "the name is not valid UTF-8"))
}
unsafe fn input<'a>(bytes: abi::Bytes) -> Result<&'a [u8]> {
    if bytes.len == 0 {
        return Ok(&[]);
    }
    if bytes.ptr.is_null() || bytes.len > DEFAULT_QUOTA as usize {
        return Err(crate::fail!(
            INVALID,
            "the data pointer is null or the data is too long"
        ));
    }
    Ok(unsafe { std::slice::from_raw_parts(bytes.ptr, bytes.len) })
}
/// 解一个值，出错时说出是 `what` 里的哪一项。 / Decodes a value, naming the part of `what` that is wrong.
fn decode(what: &str, bytes: &[u8]) -> Result<Tag> {
    decode_within(what, bytes, DEFAULT_QUOTA)
}
/// 同上，占用不超过 `quota`。 / The same within `quota`.
pub(super) fn decode_within(what: &str, bytes: &[u8], quota: u64) -> Result<Tag> {
    let mut reader = Reader::new(bytes, Accounter::with_depth(quota, fields::VALUE_DEPTH));
    let tag = reader.tag().map_err(|e| {
        let at = trouble(bytes, fields::VALUE_DEPTH).unwrap_or_default();
        crate::fail!(
            INVALID,
            "{what}{at:.200} is bad NBT, after {} bytes: {e}",
            reader.read()
        )
    })?;
    if reader.read() != bytes.len() {
        return Err(crate::fail!(
            INVALID,
            "{} bytes left over after the NBT value of {what}",
            bytes.len() - reader.read()
        ));
    }
    Ok(tag)
}
/// 读不成的 NBT 坏在哪一项，例如 `.effects[2].id`；坏的是整个值时是空的，没找着时是 `None`。只在
/// 已经读失败之后走一遍，正常的值不花这份工夫。
///
/// Where unreadable NBT breaks, such as `.effects[2].id`: empty for the value itself and `None`
/// when nothing is found. Runs only after a read failed, so good values never pay for it.
fn trouble(mut bytes: &[u8], depth: u32) -> Option<String> {
    enum Level {
        List { kind: u8, next: i32, len: i32 },
        Compound,
    }
    fn take<'a>(bytes: &mut &'a [u8], len: usize) -> Option<&'a [u8]> {
        let (now, rest) = bytes.split_at_checked(len)?;
        *bytes = rest;
        Some(now)
    }
    fn length(bytes: &mut &[u8]) -> Option<i32> {
        Some(i32::from_be_bytes(take(bytes, 4)?.try_into().ok()?)).filter(|len| *len >= 0)
    }
    fn text(bytes: &mut &[u8]) -> Option<String> {
        let len = u16::from_be_bytes(take(bytes, 2)?.try_into().ok()?);
        let text = take(bytes, len.into())?;
        // 只拿来给人看，不合规矩的字节换个样子就行。
        // Only shown to people, so odd bytes may be replaced.
        Some(String::from_utf8_lossy(text).into_owned())
    }
    /// 读一个值；列表和复合只读开头，返回要接着读的那一层。
    /// Reads one value, or only the start of a list or compound, which it returns.
    fn value(bytes: &mut &[u8], kind: u8) -> Option<Option<Level>> {
        let size = match kind {
            1 => 1,
            2 => 2,
            3 | 5 => 4,
            4 | 6 => 8,
            7 => length(bytes)? as usize,
            8 => return text(bytes).map(|_| None),
            9 => {
                let kind = take(bytes, 1)?[0];
                let len = length(bytes)?;
                let level = Level::List { kind, next: 0, len };
                return (kind <= 12 && (kind != 0 || len == 0)).then_some(Some(level));
            }
            10 => return Some(Some(Level::Compound)),
            11 => length(bytes)? as usize * 4,
            12 => length(bytes)? as usize * 8,
            _ => return None,
        };
        take(bytes, size).map(|_| None)
    }
    let mut levels: Vec<(Level, usize)> = Vec::new();
    let mut path = String::new();
    let mut kind = take(&mut bytes, 1).map_or(0, |kind| kind[0]);
    loop {
        match value(&mut bytes, kind) {
            Some(Some(level)) => levels.push((level, path.len())),
            Some(None) => {}
            None => return Some(path),
        }
        if levels.len() > depth as usize {
            return Some(path);
        }
        // 往下一项走，这一层完了就退回上一层。 / On to the next item, leaving finished levels.
        loop {
            let (level, start) = levels.last_mut()?;
            path.truncate(*start);
            match level {
                Level::List { next, len, .. } if next == len => {}
                Level::List { kind: of, next, .. } => {
                    path.push_str(&format!("[{next}]"));
                    *next += 1;
                    kind = *of;
                    break;
                }
                Level::Compound => {
                    let Some(of) = take(&mut bytes, 1) else {
                        return Some(path);
                    };
                    if of[0] != 0 {
                        let Some(name) = text(&mut bytes) else {
                            return Some(path);
                        };
                        // 类型混着的列表每个元素外面包一层空名字。
                        // Lists of mixed types wrap every element under an empty name.
                        if !name.is_empty() {
                            path.push('.');
                            path.push_str(&name);
                        }
                        kind = of[0];
                        break;
                    }
                }
            }
            levels.pop();
        }
    }
}
pub(super) fn encode(tag: &Tag) -> Vec<u8> {
    let mut bytes = Vec::new();
    tag.write_network(&mut bytes);
    bytes
}
pub(super) fn valid_item(item: &ItemStack) -> Result<()> {
    if !(0..items::ITEMS.len() as i32).contains(&item.item)
        || item.count < 0
        || (item.item == items::AIR) != (item.count == 0)
    {
        return Err(crate::fail!(
            INVALID,
            "there is no item with id {} and count {}",
            item.item,
            item.count
        ));
    }
    validate_stack(item).map_err(|e| crate::fail!(INVALID, "the item is not valid: {e}"))
}
pub(crate) unsafe extern "C" fn open_chest(
    player: Handle,
    title: abi::Str,
    slots: *const Handle,
    count: u32,
    user: u64,
    out: *mut i32,
) -> Status {
    if out.is_null() || slots.is_null() || !(9..=54).contains(&count) || !count.is_multiple_of(9) {
        return early!(
            INVALID,
            "a null pointer, or {count} slots where only 9 to 54 in nines fit"
        );
    }
    let Some(title) = (unsafe { title.as_str() }) else {
        return early!(INVALID, "the title is not valid UTF-8");
    };
    let handles = unsafe { std::slice::from_raw_parts(slots, count as usize) };
    let result = access(|frame, ctx, items| {
        let mut icons = Vec::with_capacity(handles.len());
        let mut encoded = Vec::new();
        for &handle in handles {
            if handle == 0 {
                icons.push(ItemStack::empty());
                continue;
            }
            let item = items.item(handle)?;
            valid_item(item)?;
            item.write(&mut encoded);
            if encoded.len() > 256 * 1024 {
                return Err(crate::fail!(INVALID, "the items take more than 256 KiB"));
            }
            icons.push(item.clone());
        }
        ctx.open_chest(frame.index, player, title, icons, user)
    });
    traced!(unsafe { output(out, result) })
}

pub(crate) unsafe extern "C" fn item_from_slot(
    target: DataTarget,
    slot: i32,
    out: *mut Handle,
) -> Status {
    traced!(unsafe { fill(out, |_, ctx, items| items.add(ctx.copy_slot(target, slot)?)) })
}
pub(crate) unsafe extern "C" fn item_to_slot(
    target: DataTarget,
    slot: i32,
    item: Handle,
) -> Status {
    traced!(status(access(|_, ctx, items| {
        let item = items.item(item)?;
        valid_item(item)?;
        ctx.write_slot(target, slot, item)
    })))
}
pub(crate) unsafe extern "C" fn item_new(value: abi::Item, out: *mut Handle) -> Status {
    traced!(unsafe {
        fill(out, |_, _, items| {
            let item = ItemStack::new(value.id, value.count);
            valid_item(&item)?;
            items.add(item)
        })
    })
}
pub(crate) unsafe extern "C" fn item_info(item: Handle, out: *mut abi::Item) -> Status {
    traced!(unsafe {
        fill(out, |_, _, items| {
            let item = items.item(item)?;
            Ok(abi::Item {
                id: item.item,
                count: item.count,
            })
        })
    })
}
pub(crate) unsafe extern "C" fn item_count(item: Handle, count: i32) -> Status {
    traced!(status(access(|_, _, items| {
        let current = items.item(item)?;
        if !(0..=99).contains(&count) || (count == 0) != (current.item == items::AIR) {
            return Err(crate::fail!(
                INVALID,
                "a count of {count} does not fit this item"
            ));
        }
        current.count = count;
        Ok(())
    })))
}
pub(crate) unsafe extern "C" fn item_encode(item: Handle, out: *mut abi::TextBuffer) -> Status {
    let bytes = access(|_, _, items| {
        let s = items.item(item)?;
        let tag = stack::encode_stack(s.item, s.count, &s.patch())
            .map_err(|_| Status::INVALID)?
            .to_tag();
        Ok(encode(&tag))
    });
    traced!(unsafe { bytes_out(out, bytes.as_deref().map_err(|e| *e)) })
}
pub(crate) unsafe extern "C" fn item_decode(bytes: abi::Bytes, out: *mut Handle) -> Status {
    traced!(unsafe {
        fill(out, |_, _, items| {
            let tag = decode("the item", input(bytes)?)?;
            let (kind, count, patch) = stack::decode_stack(&tag)
                .map_err(|e| crate::fail!(INVALID, "the item cannot be read: {e}"))?;
            let mut item = ItemStack::new(kind, count);
            (item.added, item.removed) = patch.to_opaque();
            valid_item(&item)?;
            items.add(item)
        })
    })
}

fn component_type(name: &str) -> Result<i32> {
    read::registry_id(Registry::DATA_COMPONENT_TYPE, &Tag::String(name.to_owned()))
        .map_err(|_| crate::fail!(INVALID, "{name:?} is not a data component"))
}
fn component_bytes(item: &ItemStack, kind: i32) -> Result<Vec<u8>> {
    let value = component(item, kind).ok_or(Status::NOT_FOUND)?;
    let encoded = components::encode_value(&value, 0).map_err(|_| Status::INVALID)?;
    if matches!(kind, kinds::CUSTOM_NAME | kinds::LORE) {
        Ok(
            mc_bamboo_protocol::components::archive::dynamic::dyn_to_json(&encoded)
                .to_string()
                .into_bytes(),
        )
    } else {
        Ok(encode(&encoded.to_tag()))
    }
}
fn set_component(item: &mut ItemStack, kind: i32, bytes: &[u8]) -> Result<()> {
    if item.is_empty() || stack::is_transient(kind) {
        return Err(crate::fail!(
            INVALID,
            "the item is empty, or the component is never saved"
        ));
    }
    let entry = if bytes.is_empty() {
        PatchEntry::Removed
    } else {
        let tag = if matches!(kind, kinds::CUSTOM_NAME | kinds::LORE) {
            let json = serde_json::from_slice(bytes)
                .map_err(|e| crate::fail!(INVALID, "bad JSON: {e}"))?;
            mc_bamboo_nbt::json::json_to_tag(&json)
        } else {
            decode("the component", bytes)?
        };
        let mut value = components::decode_value(kind, &tag, 0)
            .map_err(|e| crate::fail!(INVALID, "the component value is not valid: {e}"))?;
        let check_text = |line: &mut mc_bamboo_protocol::text::Component| -> Result<()> {
            *line = mc_bamboo_protocol::components::text::checked_component(line.tag())
                .ok_or_else(|| crate::fail!(INVALID, "not a text component"))?;
            Ok(())
        };
        match &mut value {
            ComponentValue::CustomName(line) => check_text(line)?,
            ComponentValue::Lore(lines) => lines.iter_mut().try_for_each(check_text)?,
            _ => {}
        }
        components::encode_value(&value, 0).map_err(|_| Status::INVALID)?;
        PatchEntry::Set(value)
    };
    patch_item(item, kind, entry);
    Ok(())
}
fn patch_item(item: &mut ItemStack, kind: i32, entry: PatchEntry) {
    let remove = matches!(entry, PatchEntry::Removed);
    let prototype = defaults::of_item(item.item).get(kind);
    let value = match entry {
        PatchEntry::Set(value) => Some(value),
        PatchEntry::Removed => None,
    };
    // 保留其它组件的原始字节，包括只有网络表示的组件。
    // Preserve other payloads verbatim, including stream-only components.
    item.removed.retain(|id| *id != kind);
    if let Some(value) = value.filter(|value| Some(value) != prototype) {
        let mut bytes = Vec::new();
        value.write(&mut bytes);
        if let Some((_, payload)) = item.added.iter_mut().find(|(id, _)| *id == kind) {
            *payload = bytes;
        } else {
            item.added.push((kind, bytes));
        }
    } else {
        item.added.retain(|(id, _)| *id != kind);
        if remove && prototype.is_some() {
            item.removed.push(kind);
        }
    }
    if kind == kinds::BUNDLE_CONTENTS {
        item.bundle_selected = None;
    }
}
pub(crate) unsafe extern "C" fn item_component(
    item: Handle,
    name: abi::Str,
    out: *mut abi::TextBuffer,
) -> Status {
    let bytes =
        access(|_, _, items| component_bytes(items.item(item)?, component_type(text(name)?)?));
    traced!(unsafe { bytes_out(out, bytes.as_deref().map_err(|e| *e)) })
}
pub(crate) unsafe extern "C" fn set_item_component(
    item: Handle,
    name: abi::Str,
    bytes: abi::Bytes,
) -> Status {
    traced!(status(access(|_, _, items| {
        set_component(items.item(item)?, component_type(text(name)?)?, unsafe {
            input(bytes)
        }?)
    })))
}

/// 物品的自定义数据里放插件字段的那一项。 / The entry of an item's custom data for plugin fields.
const ITEM_FIELDS: &str = "PublicBukkitValues";

/// 一个组件在这件物品上的值，只解它自己。 / A component as this item has it, decoding no other.
fn component(item: &ItemStack, kind: i32) -> Option<Cow<'static, ComponentValue>> {
    match item.patch_entry(kind) {
        Some(PatchEntry::Set(value)) => Some(Cow::Owned(value)),
        Some(PatchEntry::Removed) => None,
        None => defaults::of_item(item.item).get(kind).map(Cow::Borrowed),
    }
}
fn custom_data(item: &ItemStack) -> Cow<'static, [(String, Tag)]> {
    match component(item, kinds::CUSTOM_DATA) {
        Some(Cow::Owned(ComponentValue::CustomData(fields))) => Cow::Owned(fields),
        Some(Cow::Borrowed(ComponentValue::CustomData(fields))) => Cow::Borrowed(fields),
        _ => Cow::Borrowed(&[]),
    }
}
fn look(
    ctx: &mut dyn Context,
    items: &mut ItemCopies,
    target: DataTarget,
    look: &mut fields::Look<'_>,
) -> Result<()> {
    if target.kind == abi::DATA_ITEM {
        fields::look_in(&custom_data(items.item(target.owner)?), ITEM_FIELDS, look)
    } else {
        ctx.look_persistent(target, look)
    }
}
fn edit(
    ctx: &mut dyn Context,
    items: &mut ItemCopies,
    target: DataTarget,
    edit: &mut fields::Edit<'_>,
) -> Result<()> {
    if target.kind != abi::DATA_ITEM {
        return ctx.edit_persistent(target, edit);
    }
    let item = items.item(target.owner)?;
    if item.is_empty() {
        return Err(Status::INVALID);
    }
    let mut data = custom_data(item).into_owned();
    if fields::edit_in(&mut data, ITEM_FIELDS, edit)? {
        let entry = if data.is_empty() {
            PatchEntry::Removed
        } else {
            PatchEntry::Set(ComponentValue::CustomData(data))
        };
        patch_item(item, kinds::CUSTOM_DATA, entry);
    }
    Ok(())
}
/// 最外面一层必须正好是要的种类，里面放什么都行。
/// The value itself must be exactly the kind asked for; anything may be inside.
fn typed(name: &str, value: &Tag, kind: u8) -> Result<()> {
    let called = |kind: u8| KINDS.get(usize::from(kind).wrapping_sub(1)).copied();
    let id = kind_of(value);
    if id == kind {
        return Ok(());
    }
    Err(crate::fail!(
        INVALID,
        "{name} is of the kind {}, not {}",
        called(id).unwrap_or("end"),
        called(kind).unwrap_or("any there is")
    ))
}
/// NBT 的种类，从 1 号起。 / NBT kinds from number 1 on.
const KINDS: [&str; 12] = [
    "byte",
    "short",
    "int",
    "long",
    "float",
    "double",
    "byte array",
    "string",
    "list",
    "compound",
    "int array",
    "long array",
];
/// 种类的 NBT 编号。 / The NBT id of a kind.
fn kind_of(tag: &Tag) -> u8 {
    match tag {
        Tag::Byte(_) => 1,
        Tag::Short(_) => 2,
        Tag::Int(_) => 3,
        Tag::Long(_) => 4,
        Tag::Float(_) => 5,
        Tag::Double(_) => 6,
        Tag::ByteArray(_) => 7,
        Tag::String(_) => 8,
        Tag::List(_) => 9,
        Tag::Compound(_) => 10,
        Tag::IntArray(_) => 11,
        Tag::LongArray(_) => 12,
    }
}
pub(crate) unsafe extern "C" fn persistent_get(
    target: DataTarget,
    name: abi::Str,
    kind: u8,
    out: *mut abi::TextBuffer,
) -> Status {
    traced!(status(access(|frame, ctx, items| {
        let name = text(name)?;
        let key = Key::new(frame.plugin.id(), name)?;
        look(ctx, items, target, &mut |fields| {
            let value = key.find(fields).ok_or(Status::NOT_FOUND)?;
            typed(name, value, kind)?;
            match unsafe { value_out(out, value) } {
                Status::OK => Ok(()),
                failed => Err(failed),
            }
        })
    })))
}
/// 数值直接写给插件，别的才先编成一段字节。
/// Numbers go straight to the plugin; only other values are encoded into a buffer first.
unsafe fn value_out(out: *mut abi::TextBuffer, value: &Tag) -> Status {
    let mut number = [0; 9];
    let used = match value {
        Tag::Byte(v) => {
            number[1] = *v as u8;
            2
        }
        Tag::Int(v) => {
            number[1..5].copy_from_slice(&v.to_be_bytes());
            5
        }
        Tag::Long(v) => {
            number[1..].copy_from_slice(&v.to_be_bytes());
            9
        }
        Tag::Double(v) => {
            number[1..].copy_from_slice(&v.to_be_bytes());
            9
        }
        _ => return unsafe { bytes_out(out, Ok(&encode(value))) },
    };
    number[0] = kind_of(value);
    unsafe { bytes_out(out, Ok(&number[..used])) }
}
pub(crate) unsafe extern "C" fn persistent_set(
    target: DataTarget,
    name: abi::Str,
    kind: u8,
    bytes: abi::Bytes,
) -> Status {
    traced!(status(access(|frame, ctx, items| {
        let name = text(name)?;
        let key = Key::new(frame.plugin.id(), name)?;
        let value = decode(name, unsafe { input(bytes) }?)?;
        typed(name, &value, kind)?;
        let room = if target.kind == abi::DATA_CHUNK {
            fields::CHUNK_ROOM
        } else {
            fields::OBJECT_ROOM
        };
        let mut value = Some(value);
        edit(ctx, items, target, &mut |fields| {
            key.put(fields, value.take().ok_or(Status::UNAVAILABLE)?, room)
        })
    })))
}
pub(crate) unsafe extern "C" fn persistent_remove(target: DataTarget, name: abi::Str) -> Status {
    traced!(status(access(|frame, ctx, items| {
        let key = Key::new(frame.plugin.id(), text(name)?)?;
        edit(ctx, items, target, &mut |fields| Ok(key.remove(fields)))
    })))
}
pub(crate) unsafe extern "C" fn persistent_has(
    target: DataTarget,
    name: abi::Str,
    out: *mut u8,
) -> Status {
    traced!(unsafe {
        fill(out, |frame, ctx, items| {
            let key = Key::new(frame.plugin.id(), text(name)?)?;
            let mut found = false;
            look(ctx, items, target, &mut |fields| {
                found = key.find(fields).is_some();
                Ok(())
            })?;
            Ok(u8::from(found))
        })
    })
}
pub(crate) unsafe extern "C" fn persistent_keys(
    target: DataTarget,
    out: *mut abi::TextBuffer,
) -> Status {
    let result = access(|frame, ctx, items| {
        let id = frame.plugin.id();
        let mut json = Vec::new();
        look(ctx, items, target, &mut |fields| {
            let mut keys: Vec<_> = fields
                .iter()
                .map(|(key, _)| key.as_str())
                .filter(|key| fields::in_namespace(key, id).is_some())
                .collect();
            keys.sort_unstable();
            json = serde_json::to_vec(&keys).map_err(|_| Status::INVALID)?;
            Ok(())
        })?;
        Ok(json)
    });
    traced!(unsafe { bytes_out(out, result.as_deref().map_err(|e| *e)) })
}

impl ItemCopies {
    fn stack(&self, handle: Handle, empty: &ItemStack) -> Result<ItemStack> {
        if handle == 0 {
            return Ok(empty.clone());
        }
        self.0.get(&handle).cloned().ok_or_else(|| gone(handle))
    }

    fn edits(&self, edits: &[abi::SlotEdit]) -> Result<Vec<super::SlotChange>> {
        let mut used = 0_u64;
        let empty = ItemStack::empty();
        edits
            .iter()
            .map(|edit| {
                if !(0..=40).contains(&edit.slot) || used & (1 << edit.slot) != 0 {
                    return Err(crate::fail!(
                        INVALID,
                        "slot {} does not exist or is edited twice",
                        edit.slot
                    ));
                }
                used |= 1 << edit.slot;
                let replacement = self.stack(edit.replacement, &empty)?;
                valid_item(&replacement)?;
                if replacement.count > replacement.max_stack_size() {
                    return Err(crate::fail!(
                        INVALID,
                        "slot {} would hold {}, over a full stack",
                        edit.slot,
                        replacement.count
                    ));
                }
                Ok(super::SlotChange {
                    slot: edit.slot,
                    expected: self.stack(edit.expected, &empty)?,
                    replacement,
                })
            })
            .collect()
    }
}
pub(crate) unsafe extern "C" fn item_matches(
    a: Handle,
    b: Handle,
    ignore_count: u8,
    out: *mut u8,
) -> Status {
    if ignore_count > 1 {
        return early!(INVALID, "ignore_count is {ignore_count}, not 0 or 1");
    }
    let matches = access(|_, _, items| {
        let empty = ItemStack::empty();
        let mut a = items.stack(a, &empty)?;
        let b = items.stack(b, &empty)?;
        if ignore_count == 1 {
            a.count = b.count;
        }
        Ok(u8::from(a == b && a.bundle_selected == b.bundle_selected))
    });
    traced!(unsafe { output(out, matches) })
}
pub(crate) unsafe extern "C" fn commit_slots(
    target: DataTarget,
    edits: *const abi::SlotEdit,
    count: u32,
    conflict: *mut i32,
) -> Status {
    // Check the result buffer before the first possible side effect.
    if conflict.is_null() || edits.is_null() || !(1..=41).contains(&count) {
        return early!(
            INVALID,
            "a null pointer, or {count} edits where 1 to 41 fit"
        );
    }
    let edits = unsafe { std::slice::from_raw_parts(edits, count as usize) };
    let result = access(|_, ctx, items| ctx.commit_slots(target, &items.edits(edits)?));
    traced!(unsafe { output(conflict, result) })
}

#[cfg(test)]
mod slot_tests {
    use super::*;
    #[test]
    fn invalid_edits_fail_before_reaching_the_world() {
        let _binding = mc_bamboo_data::world_data::bind_built_in();
        let mut items = ItemCopies::default();
        let handle = items.add(ItemStack::new(items::DIAMOND, 1)).unwrap();
        let edit = abi::SlotEdit {
            slot: 0,
            expected: 0,
            replacement: handle,
        };
        let batch = items.edits(&[edit]).unwrap();
        assert!(batch[0].expected.is_empty());
        assert_eq!(batch[0].replacement.item, items::DIAMOND);
        assert_eq!(items.edits(&[edit, edit]).err(), Some(Status::INVALID));
        assert_eq!(
            ItemCopies::default().edits(&[edit]).err(),
            Some(Status::NO_CONTEXT)
        );
        items.item(handle).unwrap().count = 65;
        assert_eq!(items.edits(&[edit]).err(), Some(Status::INVALID));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 坏在哪一项就说哪一项，好的值一项也不说。
    /// Names exactly the item that is broken, and nothing for a good value.
    #[test]
    fn broken_nbt_is_located() {
        let id = |tag| Tag::Compound(vec![("ok".into(), Tag::Short(1)), ("id".into(), tag)]);
        let good = Tag::Compound(vec![
            ("gold".into(), Tag::Int(7)),
            (
                "effects".into(),
                Tag::List(vec![
                    id(Tag::String("a".into())),
                    id(Tag::LongArray(vec![1, 2])),
                    id(Tag::String("poison".into())),
                ]),
            ),
            ("empty".into(), Tag::List(Vec::new())),
            (
                "mixed".into(),
                Tag::List(vec![Tag::Byte(1), Tag::Float(2.)]),
            ),
        ]);
        let bytes = encode(&good);
        assert_eq!(decode("saved", &bytes), Ok(good));
        assert_eq!(trouble(&bytes, 448), None);

        // 把 "poison" 前面的长度改得比剩下的还长。 / Make the length of "poison" run past the end.
        let mut wrong = bytes.clone();
        let at = bytes.windows(6).position(|part| part == b"poison").unwrap();
        wrong[at - 2..at].copy_from_slice(&[0xff, 0xff]);
        assert_eq!(trouble(&wrong, 448).as_deref(), Some(".effects[2].id"));
        // 没有这种种类。 / There is no such kind.
        let mut wrong = bytes.clone();
        // 种类、名字长度（2 字节）、名字、字符串长度（2 字节）。
        // The kind, two bytes of name length, the name and two bytes of text length.
        assert_eq!(wrong[at - 7..at - 2], [8, 0, 2, b'i', b'd']);
        wrong[at - 7] = 99;
        assert_eq!(trouble(&wrong, 448).as_deref(), Some(".effects[2].id"));
    }

    #[test]
    fn a_value_nested_too_deep_and_every_cut_are_refused() {
        let mut deep = Tag::Int(1);
        for _ in 0..fields::VALUE_DEPTH + 1 {
            deep = Tag::Compound(vec![("d".into(), deep)]);
        }
        let bytes = encode(&deep);
        assert!(decode("saved", &bytes).is_err());
        assert!(
            trouble(&bytes, fields::VALUE_DEPTH)
                .unwrap()
                .starts_with(".d.d.d")
        );
        deep.release();

        let value = Tag::Compound(vec![
            (
                "list".into(),
                Tag::List(vec![Tag::Double(1.), Tag::Double(2.)]),
            ),
            ("ints".into(), Tag::IntArray(vec![1, 2, 3])),
        ]);
        let bytes = encode(&value);
        for cut in 0..bytes.len() {
            assert!(decode("saved", &bytes[..cut]).is_err(), "{cut}");
            assert!(trouble(&bytes[..cut], 448).is_some(), "{cut}");
        }
    }
}
