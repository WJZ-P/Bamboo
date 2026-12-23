//! On-demand queries only. No ticking, chunk loading or cached world references.
use super::{Handle, Status, abi, context, fault::traced, fill, output, text};
use crate::states::{self, namespaced};
use mc_bamboo_data::{self as data, registries, world_registries};
use std::borrow::Cow;

const BIOMES: &str = "minecraft:worldgen/biome";

/// 这条线程上有没有随数据包的表（群系、伤害类型、标签）。只有世界的回调里有；装载插件时一律
/// 没有，哪怕线程上绑着世界。
/// Whether this thread has the tables from data packs: biomes, damage types, tags. Only callbacks
/// with a world do; a loading plugin never does, even on a thread that is bound to one.
fn from_packs() -> bool {
    !crate::loading() && data::world_data::bound()
}

#[cold]
fn no_packs() -> Status {
    crate::fail!(
        UNAVAILABLE,
        "biomes, damage types and tags come from data packs, which need a callback with a world"
    )
}

fn resolve(kind: u8, key: &str) -> Result<i32, Status> {
    match kind {
        abi::REGISTRY_BLOCK => data::block_id_by_name(key),
        abi::REGISTRY_ITEM => data::item_id_by_name(key),
        abi::REGISTRY_ENTITY_TYPE => registries::entity_type::by_name(key),
        abi::REGISTRY_EFFECT => registries::mob_effect::by_name(key),
        abi::REGISTRY_SOUND => data::SOUND_EVENTS
            .iter()
            .position(|v| v.name == key)
            .map(|i| i as i32),
        abi::REGISTRY_ATTRIBUTE => registries::attribute::by_name(key),
        abi::REGISTRY_DAMAGE_TYPE if from_packs() => {
            world_registries::id_of("minecraft:damage_type", key).map(|i| i as i32)
        }
        abi::REGISTRY_DAMAGE_TYPE => return Err(no_packs()),
        abi::REGISTRY_BIOME if from_packs() => {
            world_registries::id_of(BIOMES, key).map(|i| i as i32)
        }
        abi::REGISTRY_BIOME => return Err(no_packs()),
        _ => return Err(crate::fail!(INVALID, "there is no registry kind {kind}")),
    }
    .ok_or_else(|| crate::fail!(NOT_FOUND, "{key} is not registered"))
}

fn key(kind: u8, id: i32) -> Result<Cow<'static, str>, Status> {
    let index = usize::try_from(id).map_err(|_| Status::NOT_FOUND)?;
    match kind {
        abi::REGISTRY_ITEM => data::items::ITEMS.get(index).map(|v| v.name),
        abi::REGISTRY_BLOCK => data::blocks::BLOCKS.get(index).map(|v| v.name),
        abi::REGISTRY_ENTITY_TYPE => registries::entity_type::name_of(id),
        abi::REGISTRY_EFFECT => registries::mob_effect::name_of(id),
        abi::REGISTRY_SOUND => data::SOUND_EVENTS.get(index).map(|v| v.name),
        abi::REGISTRY_ATTRIBUTE => registries::attribute::name_of(id),
        abi::REGISTRY_DAMAGE_TYPE if from_packs() => {
            return world_registries::key("minecraft:damage_type", index).ok_or(Status::NOT_FOUND);
        }
        abi::REGISTRY_DAMAGE_TYPE => return Err(no_packs()),
        abi::REGISTRY_BIOME if from_packs() => {
            return world_registries::key(BIOMES, index).ok_or(Status::NOT_FOUND);
        }
        abi::REGISTRY_BIOME => return Err(no_packs()),
        _ => return Err(crate::fail!(INVALID, "there is no registry kind {kind}")),
    }
    .map(Cow::Borrowed)
    .ok_or(Status::NOT_FOUND)
}

fn tagged(kind: u8, id: i32, tag: &str) -> Result<bool, Status> {
    let registry = match kind {
        abi::REGISTRY_BLOCK => "minecraft:block",
        abi::REGISTRY_ITEM => "minecraft:item",
        abi::REGISTRY_ENTITY_TYPE => "minecraft:entity_type",
        abi::REGISTRY_EFFECT => "minecraft:mob_effect",
        abi::REGISTRY_SOUND => "minecraft:sound_event",
        abi::REGISTRY_ATTRIBUTE => "minecraft:attribute",
        abi::REGISTRY_DAMAGE_TYPE => "minecraft:damage_type",
        abi::REGISTRY_BIOME => BIOMES,
        _ => return Err(crate::fail!(INVALID, "there is no registry kind {kind}")),
    };
    if !from_packs() {
        return Err(no_packs());
    }
    key(kind, id)?;
    let tags = data::active_tags();
    if tags.group(registry).is_none() {
        return Err(no_packs());
    }
    let (group, idx) = tags
        .index_of(registry, tag)
        .ok_or_else(|| crate::fail!(NOT_FOUND, "tag {tag} is not in {registry}"))?;
    Ok(tags.contains(group, idx, id as usize))
}

unsafe fn input<'a>(value: abi::Str) -> Result<&'a str, Status> {
    if value.len == 0 || value.len > 4096 || value.ptr.is_null() {
        return Err(crate::fail!(
            INVALID,
            "the text is empty, null or over 4096 bytes"
        ));
    }
    unsafe { value.as_str() }.ok_or_else(|| crate::fail!(INVALID, "the text is not valid UTF-8"))
}

// 查表的几个都不要上下文，任何线程上都行。 / Lookups need no context and work on any thread.
pub(crate) unsafe extern "C" fn registry_id(kind: u8, name: abi::Str, out: *mut i32) -> Status {
    traced!(unsafe {
        let id = input(name).and_then(|name| resolve(kind, &namespaced(name)));
        output(out, id)
    })
}
pub(crate) unsafe extern "C" fn registry_key(
    kind: u8,
    id: i32,
    out: *mut abi::TextBuffer,
) -> Status {
    traced!(unsafe { text(out, key(kind, id).as_deref().map_err(|s| *s)) })
}
pub(crate) unsafe extern "C" fn in_tag(kind: u8, id: i32, tag: abi::Str, out: *mut u8) -> Status {
    traced!(unsafe {
        let tagged = input(tag).and_then(|tag| tagged(kind, id, &namespaced(tag)));
        output(out, tagged.map(u8::from))
    })
}
pub(crate) unsafe extern "C" fn parse_state(value: abi::Str, out: *mut Handle) -> Status {
    traced!(unsafe { output(out, input(value).and_then(states::parse)) })
}
pub(crate) unsafe extern "C" fn format_state(state: Handle, out: *mut abi::TextBuffer) -> Status {
    traced!(unsafe { text(out, states::format(state).as_deref().map_err(|s| *s)) })
}
pub(crate) unsafe extern "C" fn context_kind(out: *mut u8) -> Status {
    unsafe { fill(out, |ctx, _| ctx.context_kind()) }
}
pub(crate) unsafe extern "C" fn owns_chunk(dim: Handle, x: i32, z: i32, out: *mut u8) -> Status {
    unsafe { fill(out, |ctx, _| ctx.owns_chunk(dim, x, z).map(u8::from)) }
}

fn volume(area: abi::Area) -> Result<usize, Status> {
    let (lo, hi) = (area.min, area.max);
    if lo.x >= hi.x
        || lo.y >= hi.y
        || lo.z >= hi.z
        || lo.x < -30_000_000
        || hi.x > 30_000_001
        || lo.z < -30_000_000
        || hi.z > 30_000_001
        || lo.y < -2048
        || hi.y > 2048
    {
        return Err(crate::fail!(
            INVALID,
            "the area is empty or outside the world: {lo:?} to {hi:?}, the end is exclusive"
        ));
    }
    let columns = |a: i32, b: i32| i64::from(((b - 1) >> 4) - (a >> 4) + 1);
    if columns(lo.x, hi.x) * columns(lo.z, hi.z) > 16 {
        return Err(crate::fail!(REFUSED, "the area spans more than 16 chunks"));
    }
    let n = i64::from(hi.x - lo.x) * i64::from(hi.y - lo.y) * i64::from(hi.z - lo.z);
    usize::try_from(n).map_err(|_| Status::REFUSED)
}

unsafe fn copy_rows<T: Copy>(
    out: *mut T,
    capacity: u32,
    count: *mut u32,
    values: Result<Vec<T>, Status>,
) -> Status {
    if count.is_null() {
        return crate::fail!(INVALID, "the count pointer is null");
    }
    let values = match values {
        Ok(v) => v,
        Err(s) => return s,
    };
    unsafe { count.write(values.len() as u32) };
    if values.len() > capacity as usize {
        return Status::TOO_OLD;
    }
    if !values.is_empty() {
        if out.is_null() {
            return super::no_output();
        }
        unsafe { std::ptr::copy_nonoverlapping(values.as_ptr(), out, values.len()) }
    }
    Status::OK
}
/// 一次最多读这么多格，正好八个区块段。 / Most cells of one read, exactly eight sections.
const SNAPSHOT_BLOCKS: usize = 32_768;

pub(crate) unsafe extern "C" fn snapshot_blocks(
    area: abi::Area,
    out: *mut Handle,
    capacity: u32,
    count: *mut u32,
) -> Status {
    context(|ctx, _| {
        if count.is_null() {
            return crate::fail!(INVALID, "the count pointer is null");
        }
        let cells = match volume(area) {
            Ok(cells) if cells <= SNAPSHOT_BLOCKS => cells,
            Ok(cells) => {
                return crate::fail!(
                    REFUSED,
                    "{cells} blocks are over the {} of one call",
                    SNAPSHOT_BLOCKS
                );
            }
            Err(status) => return status,
        };
        match ctx.context_kind() {
            Ok(abi::CONTEXT_ISLAND | abi::CONTEXT_WORLD) => {}
            Ok(_) => {
                return crate::fail!(
                    UNAVAILABLE,
                    "this callback holds only one block or entity; schedule a task to read more"
                );
            }
            Err(status) => return status,
        }
        unsafe { count.write(cells as u32) };
        if cells > capacity as usize {
            return Status::TOO_OLD;
        }
        if out.is_null() {
            return super::no_output();
        }
        // 直接写进插件自己的缓冲，中间不再倒一手。 / Written straight into the plugin's buffer.
        let out = unsafe { std::slice::from_raw_parts_mut(out.cast(), cells) };
        ctx.read_blocks(area, out).err().unwrap_or(Status::OK)
    })
}
pub(crate) unsafe extern "C" fn players_in(
    area: abi::Area,
    out: *mut Handle,
    capacity: u32,
    count: *mut u32,
) -> Status {
    context(|ctx, _| unsafe {
        copy_rows(
            out,
            capacity,
            count,
            volume(area).and_then(|_| ctx.players_in(area)),
        )
    })
}

fn entity_filter(id: i32) -> Result<Option<i32>, Status> {
    match id {
        abi::ENTITY_TYPE_ANY => Ok(None),
        registries::entity_type::PLAYER => {
            Err(crate::fail!(INVALID, "players come from players_in"))
        }
        _ if registries::entity_type::name_of(id).is_some() => Ok(Some(id)),
        _ => Err(crate::fail!(INVALID, "there is no entity type {id}")),
    }
}

pub(crate) unsafe extern "C" fn entities_in(
    area: abi::Area,
    entity_type: i32,
    out: *mut abi::EntitySubject,
    capacity: u32,
    count: *mut u32,
) -> Status {
    context(|ctx, _| {
        let rows = volume(area)
            .and_then(|_| entity_filter(entity_type))
            .and_then(|kind| ctx.entities_in(area, kind));
        unsafe { copy_rows(out, capacity, count, rows) }
    })
}

pub(crate) unsafe extern "C" fn raycast_entity(
    from: abi::Location,
    to: abi::Location,
    exclude: Handle,
    out: *mut abi::EntityHit,
) -> Status {
    unsafe { fill(out, |ctx, _| ctx.raycast_entity(from, to, exclude)) }
}

#[cfg(test)]
mod tests {
    use super::{super::Context, *};

    #[test]
    fn lookup_and_tags_distinguish_bad_id_unknown_key_and_no_table() {
        let _binding = data::world_data::bind_built_in();
        for (kind, name) in [
            (abi::REGISTRY_ITEM, "minecraft:diamond"),
            (abi::REGISTRY_BLOCK, "minecraft:oak_log"),
            (abi::REGISTRY_ENTITY_TYPE, "minecraft:zombie"),
            (abi::REGISTRY_EFFECT, "minecraft:speed"),
            (abi::REGISTRY_SOUND, "minecraft:entity.zombie.ambient"),
            (abi::REGISTRY_BIOME, "minecraft:plains"),
            (abi::REGISTRY_ATTRIBUTE, "minecraft:max_health"),
            (abi::REGISTRY_DAMAGE_TYPE, "minecraft:fall"),
        ] {
            let id = resolve(kind, name).unwrap();
            assert_eq!(key(kind, id).unwrap(), name);
            assert_eq!(key(kind, -1), Err(Status::NOT_FOUND));
            assert_eq!(resolve(kind, "invalid:missing"), Err(Status::NOT_FOUND));
        }
        assert_eq!(resolve(255, "minecraft:stone"), Err(Status::INVALID));
        let log = resolve(abi::REGISTRY_BLOCK, "minecraft:oak_log").unwrap();
        assert_eq!(tagged(abi::REGISTRY_BLOCK, log, "minecraft:logs"), Ok(true));
        assert_eq!(
            tagged(abi::REGISTRY_BLOCK, log, "minecraft:missing"),
            Err(Status::NOT_FOUND)
        );
    }

    #[test]
    fn entity_types_and_snapshot_buffer_contract() {
        let _binding = data::world_data::bind_built_in();
        let kind = registries::entity_type::ZOMBIE;
        assert_eq!(entity_filter(kind), Ok(Some(kind)));
        assert_eq!(entity_filter(abi::ENTITY_TYPE_ANY), Ok(None));
        for invalid in [-2, i32::MAX, registries::entity_type::PLAYER] {
            assert_eq!(entity_filter(invalid), Err(Status::INVALID));
        }
        let row = abi::EntitySubject {
            entity: 17,
            ..Default::default()
        };
        let mut out = abi::EntitySubject::default();
        let mut count = 0;
        assert_eq!(
            unsafe { copy_rows(&mut out, 1, &mut count, Ok(vec![row; 2])) },
            Status::TOO_OLD
        );
        assert_eq!((count, out.entity), (2, 0));
        assert_eq!(
            unsafe { copy_rows(&mut out, 1, &mut count, Ok(vec![row])) },
            Status::OK
        );
        assert_eq!((count, out.entity), (1, 17));
        assert_eq!(
            unsafe { copy_rows(std::ptr::null_mut(), 1, &mut count, Ok(vec![row])) },
            Status::INVALID
        );
    }

    crate::plain_context!(Local);
    struct Local;
    impl Context for Local {
        fn context_kind(&self) -> Result<u8, Status> {
            Ok(abi::CONTEXT_ISLAND)
        }
        fn read_block(&self, _: Handle, p: abi::BlockPos) -> Result<Handle, Status> {
            if p.x < 0 {
                return Err(Status::NOT_OWNED);
            }
            Ok((p.y * 10 + p.z) as u64)
        }
    }
    #[test]
    fn snapshot_order_holes_overflow_and_short_output() {
        let mut area = abi::Area {
            dimension: 0,
            min: abi::BlockPos { x: -1, y: 0, z: 0 },
            max: abi::BlockPos { x: 1, y: 2, z: 2 },
        };
        let mut cells = [std::mem::MaybeUninit::uninit(); 8];
        Local.read_blocks(area, &mut cells).unwrap();
        assert_eq!(
            cells.map(|cell| unsafe { cell.assume_init() }),
            [u64::MAX, 0, u64::MAX, 1, u64::MAX, 10, u64::MAX, 11]
        );
        area.max.x = i32::MAX;
        assert_eq!(volume(area), Err(Status::INVALID));
        area.max.x = 256;
        assert_eq!(volume(area), Err(Status::REFUSED));
        area.max.x = 16;
        area.max.y = 0;
        assert_eq!(volume(area), Err(Status::INVALID));
    }
}
