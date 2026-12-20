//! 回调内的完整物品副本和持久数据入口。 / Callback-owned stacks and persistent fields.
use super::{Active, Context, Lease, abi, active, bytes_out, output};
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
    collections::BTreeMap,
    sync::atomic::{AtomicU64, Ordering},
};

type Fields = Vec<(String, Tag)>;
type Result<T> = std::result::Result<T, Status>;

#[derive(Default)]
pub(super) struct ItemCopies(BTreeMap<Handle, ItemStack>);
impl ItemCopies {
    fn add(&mut self, value: ItemStack) -> Result<Handle> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let handle = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
            .map_err(|_| Status::UNAVAILABLE)?;
        self.0.insert(handle, value);
        Ok(handle)
    }

    fn item(&mut self, handle: Handle) -> Result<&mut ItemStack> {
        self.0.get_mut(&handle).ok_or(Status::NO_CONTEXT)
    }
}

fn access<T>(
    f: impl FnOnce(&Active<'_>, &mut dyn Context, &mut ItemCopies) -> Result<T>,
) -> Result<T> {
    active(|s| {
        let frame = s
            .filter(|s| !s.lease.is_some_and(Lease::revoked))
            .ok_or(Status::NO_CONTEXT)?;
        let mut ctx = frame
            .context
            .try_borrow_mut()
            .map_err(|_| Status::NO_CONTEXT)?;
        let mut items = frame
            .items
            .try_borrow_mut()
            .map_err(|_| Status::NO_CONTEXT)?;
        f(frame, *ctx, &mut items)
    })
}
fn status(r: Result<()>) -> Status {
    r.err().unwrap_or(Status::OK)
}

unsafe fn input<'a>(bytes: abi::Bytes) -> Result<&'a [u8]> {
    if bytes.len == 0 {
        return Ok(&[]);
    }
    if bytes.ptr.is_null() || bytes.len > DEFAULT_QUOTA as usize {
        return Err(Status::INVALID);
    }
    Ok(unsafe { std::slice::from_raw_parts(bytes.ptr, bytes.len) })
}
fn decode(bytes: &[u8]) -> Result<Tag> {
    let mut reader = Reader::new(bytes, Accounter::new(DEFAULT_QUOTA));
    let tag = reader.tag().map_err(|_| Status::INVALID)?;
    if reader.read() != bytes.len() {
        return Err(Status::INVALID);
    }
    Ok(tag)
}
fn encode(tag: &Tag) -> Vec<u8> {
    let mut bytes = Vec::new();
    tag.write_network(&mut bytes);
    bytes
}
fn valid_item(item: &ItemStack) -> Result<()> {
    if !(0..items::ITEMS.len() as i32).contains(&item.item)
        || item.count < 0
        || (item.item == items::AIR) != (item.count == 0)
    {
        return Err(Status::INVALID);
    }
    validate_stack(item).map_err(|_| Status::INVALID)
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
        return Status::INVALID;
    }
    let Some(title) = (unsafe { title.as_str() }) else {
        return Status::INVALID;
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
                return Err(Status::INVALID);
            }
            icons.push(item.clone());
        }
        ctx.open_chest(frame.index, player, title, icons, user)
    });
    unsafe { output(out, result) }
}

pub(crate) unsafe extern "C" fn item_from_slot(
    target: DataTarget,
    slot: i32,
    out: *mut Handle,
) -> Status {
    unsafe {
        output(
            out,
            access(|_, ctx, items| items.add(ctx.copy_slot(target, slot)?)),
        )
    }
}
pub(crate) unsafe extern "C" fn item_to_slot(
    target: DataTarget,
    slot: i32,
    item: Handle,
) -> Status {
    status(access(|_, ctx, items| {
        let item = items.item(item)?;
        valid_item(item)?;
        ctx.write_slot(target, slot, item)
    }))
}
pub(crate) unsafe extern "C" fn item_new(value: abi::Item, out: *mut Handle) -> Status {
    unsafe {
        output(
            out,
            access(|_, _, items| {
                let item = ItemStack::new(value.id, value.count);
                valid_item(&item)?;
                items.add(item)
            }),
        )
    }
}
pub(crate) unsafe extern "C" fn item_info(item: Handle, out: *mut abi::Item) -> Status {
    unsafe {
        output(
            out,
            access(|_, _, items| {
                let item = items.item(item)?;
                Ok(abi::Item {
                    id: item.item,
                    count: item.count,
                })
            }),
        )
    }
}
pub(crate) unsafe extern "C" fn item_count(item: Handle, count: i32) -> Status {
    status(access(|_, _, items| {
        let current = items.item(item)?;
        if !(0..=99).contains(&count) || (count == 0) != (current.item == items::AIR) {
            return Err(Status::INVALID);
        }
        current.count = count;
        Ok(())
    }))
}
pub(crate) unsafe extern "C" fn item_encode(item: Handle, out: *mut abi::TextBuffer) -> Status {
    let bytes = access(|_, _, items| {
        let s = items.item(item)?;
        let tag = stack::encode_stack(s.item, s.count, &s.patch())
            .map_err(|_| Status::INVALID)?
            .to_tag();
        Ok(encode(&tag))
    });
    unsafe { bytes_out(out, bytes.as_deref().map_err(|e| *e)) }
}
pub(crate) unsafe extern "C" fn item_decode(bytes: abi::Bytes, out: *mut Handle) -> Status {
    unsafe {
        output(
            out,
            access(|_, _, items| {
                let tag = decode(input(bytes)?)?;
                let (kind, count, patch) =
                    stack::decode_stack(&tag).map_err(|_| Status::INVALID)?;
                let mut item = ItemStack::new(kind, count);
                (item.added, item.removed) = patch.to_opaque();
                valid_item(&item)?;
                items.add(item)
            }),
        )
    }
}

fn component_type(name: &str) -> Result<i32> {
    read::registry_id(Registry::DATA_COMPONENT_TYPE, &Tag::String(name.to_owned()))
        .map_err(|_| Status::INVALID)
}
fn component_bytes(item: &ItemStack, kind: i32) -> Result<Vec<u8>> {
    let patch = item.patch();
    let value = defaults::resolve(item.item, &patch, kind).ok_or(Status::NOT_FOUND)?;
    let encoded = components::encode_value(value, 0).map_err(|_| Status::INVALID)?;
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
        return Err(Status::INVALID);
    }
    let entry = if bytes.is_empty() {
        PatchEntry::Removed
    } else {
        let tag = if matches!(kind, kinds::CUSTOM_NAME | kinds::LORE) {
            let json = serde_json::from_slice(bytes).map_err(|_| Status::INVALID)?;
            mc_bamboo_nbt::json::json_to_tag(&json)
        } else {
            decode(bytes)?
        };
        let mut value = components::decode_value(kind, &tag, 0).map_err(|_| Status::INVALID)?;
        let check_text = |line: &mut mc_bamboo_protocol::text::Component| -> Result<()> {
            *line = mc_bamboo_protocol::components::text::checked_component(line.tag())
                .ok_or(Status::INVALID)?;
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
    let bytes = access(|_, _, items| {
        component_bytes(
            items.item(item)?,
            component_type(unsafe { name.as_str() }.ok_or(Status::INVALID)?)?,
        )
    });
    unsafe { bytes_out(out, bytes.as_deref().map_err(|e| *e)) }
}
pub(crate) unsafe extern "C" fn set_item_component(
    item: Handle,
    name: abi::Str,
    bytes: abi::Bytes,
) -> Status {
    status(access(|_, _, items| {
        set_component(
            items.item(item)?,
            component_type(unsafe { name.as_str() }.ok_or(Status::INVALID)?)?,
            unsafe { input(bytes) }?,
        )
    }))
}

fn read_fields(
    ctx: &mut dyn Context,
    items: &mut ItemCopies,
    target: DataTarget,
) -> Result<Fields> {
    if target.kind != abi::DATA_ITEM {
        return ctx.persistent_data(target);
    }
    let item = items.item(target.owner)?;
    let patch = item.patch();
    let Some(ComponentValue::CustomData(fields)) =
        defaults::resolve(item.item, &patch, kinds::CUSTOM_DATA)
    else {
        return Ok(Vec::new());
    };
    match fields
        .iter()
        .find(|(k, _)| k == "PublicBukkitValues")
        .map(|p| &p.1)
    {
        Some(Tag::Compound(v)) => Ok(v.clone()),
        None => Ok(Vec::new()),
        _ => Err(Status::INVALID),
    }
}
fn write_fields(
    ctx: &mut dyn Context,
    items: &mut ItemCopies,
    target: DataTarget,
    values: Fields,
) -> Result<()> {
    if target.kind != abi::DATA_ITEM {
        return ctx.write_persistent_data(target, values);
    }
    let item = items.item(target.owner)?;
    if item.is_empty() {
        return Err(Status::INVALID);
    }
    let patch = item.patch();
    let mut fields = match defaults::resolve(item.item, &patch, kinds::CUSTOM_DATA) {
        Some(ComponentValue::CustomData(v)) => v.clone(),
        _ => Vec::new(),
    };
    fields.retain(|(k, _)| k != "PublicBukkitValues");
    if !values.is_empty() {
        fields.push(("PublicBukkitValues".into(), Tag::Compound(values)));
    }
    patch_item(
        item,
        kinds::CUSTOM_DATA,
        if fields.is_empty() {
            PatchEntry::Removed
        } else {
            PatchEntry::Set(ComponentValue::CustomData(fields))
        },
    );
    Ok(())
}
fn key(id: &str, name: &str) -> Result<String> {
    let path = match name.split_once(':') {
        Some((ns, path)) if ns == id => path,
        Some(_) => return Err(Status::INVALID),
        None => name,
    };
    if path.is_empty()
        || path.len() + id.len() + 1 > u16::MAX as usize
        || !path
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"/._-".contains(&c))
    {
        return Err(Status::INVALID);
    }
    Ok(format!("{id}:{path}"))
}
fn typed(value: &Tag, kind: u8) -> Result<()> {
    let mut todo = vec![value];
    let mut first = true;
    while let Some(tag) = todo.pop() {
        let id = match tag {
            Tag::Byte(_) => 1,
            Tag::Int(_) => 3,
            Tag::Long(_) => 4,
            Tag::Double(_) => 6,
            Tag::ByteArray(_) => 7,
            Tag::String(_) => 8,
            Tag::Compound(fields) => {
                todo.extend(fields.iter().map(|p| &p.1));
                10
            }
            _ => return Err(Status::INVALID),
        };
        if first && id != kind {
            return Err(Status::INVALID);
        }
        first = false;
    }
    Ok(())
}
pub(crate) unsafe extern "C" fn persistent_get(
    target: DataTarget,
    name: abi::Str,
    kind: u8,
    out: *mut abi::TextBuffer,
) -> Status {
    let bytes = access(|frame, ctx, items| {
        let key = key(
            frame.plugin.id(),
            unsafe { name.as_str() }.ok_or(Status::INVALID)?,
        )?;
        let fields = read_fields(ctx, items, target)?;
        let (_, value) = fields
            .iter()
            .find(|p| p.0 == key)
            .ok_or(Status::NOT_FOUND)?;
        typed(value, kind)?;
        Ok(encode(value))
    });
    unsafe { bytes_out(out, bytes.as_deref().map_err(|e| *e)) }
}
pub(crate) unsafe extern "C" fn persistent_set(
    target: DataTarget,
    name: abi::Str,
    kind: u8,
    bytes: abi::Bytes,
) -> Status {
    status(access(|frame, ctx, items| {
        let key = key(
            frame.plugin.id(),
            unsafe { name.as_str() }.ok_or(Status::INVALID)?,
        )?;
        let value = decode(unsafe { input(bytes) }?)?;
        typed(&value, kind)?;
        let mut fields = read_fields(ctx, items, target)?;
        if let Some(p) = fields.iter_mut().find(|p| p.0 == key) {
            p.1 = value;
        } else {
            fields.push((key, value));
        }
        write_fields(ctx, items, target, fields)
    }))
}
pub(crate) unsafe extern "C" fn persistent_remove(target: DataTarget, name: abi::Str) -> Status {
    status(access(|frame, ctx, items| {
        let key = key(
            frame.plugin.id(),
            unsafe { name.as_str() }.ok_or(Status::INVALID)?,
        )?;
        let mut fields = read_fields(ctx, items, target)?;
        let len = fields.len();
        fields.retain(|p| p.0 != key);
        if fields.len() != len {
            write_fields(ctx, items, target, fields)?;
        }
        Ok(())
    }))
}
pub(crate) unsafe extern "C" fn persistent_has(
    target: DataTarget,
    name: abi::Str,
    out: *mut u8,
) -> Status {
    unsafe {
        output(
            out,
            access(|frame, ctx, items| {
                let key = key(frame.plugin.id(), name.as_str().ok_or(Status::INVALID)?)?;
                Ok(read_fields(ctx, items, target)?.iter().any(|p| p.0 == key) as u8)
            }),
        )
    }
}
pub(crate) unsafe extern "C" fn persistent_keys(
    target: DataTarget,
    out: *mut abi::TextBuffer,
) -> Status {
    let result = access(|frame, ctx, items| {
        let fields = read_fields(ctx, items, target)?;
        let id = frame.plugin.id();
        let mut keys: Vec<_> = fields
            .iter()
            .map(|p| p.0.as_str())
            .filter(|k| k.split_once(':').is_some_and(|(ns, _)| ns == id))
            .collect();
        keys.sort_unstable();
        serde_json::to_vec(&keys).map_err(|_| Status::INVALID)
    });
    unsafe { bytes_out(out, result.as_deref().map_err(|e| *e)) }
}

impl ItemCopies {
    fn stack(&self, handle: Handle, empty: &ItemStack) -> Result<ItemStack> {
        if handle == 0 {
            return Ok(empty.clone());
        }
        self.0.get(&handle).cloned().ok_or(Status::NO_CONTEXT)
    }

    fn edits(&self, edits: &[abi::SlotEdit]) -> Result<Vec<super::SlotChange>> {
        let mut used = 0_u64;
        let empty = ItemStack::empty();
        edits
            .iter()
            .map(|edit| {
                if !(0..=40).contains(&edit.slot) || used & (1 << edit.slot) != 0 {
                    return Err(Status::INVALID);
                }
                used |= 1 << edit.slot;
                let replacement = self.stack(edit.replacement, &empty)?;
                valid_item(&replacement)?;
                if replacement.count > replacement.max_stack_size() {
                    return Err(Status::INVALID);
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
        return Status::INVALID;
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
    unsafe { output(out, matches) }
}
pub(crate) unsafe extern "C" fn commit_slots(
    target: DataTarget,
    edits: *const abi::SlotEdit,
    count: u32,
    conflict: *mut i32,
) -> Status {
    // Check the result buffer before the first possible side effect.
    if conflict.is_null() || edits.is_null() || !(1..=41).contains(&count) {
        return Status::INVALID;
    }
    let edits = unsafe { std::slice::from_raw_parts(edits, count as usize) };
    let result = access(|_, ctx, items| ctx.commit_slots(target, &items.edits(edits)?));
    unsafe { output(conflict, result) }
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
