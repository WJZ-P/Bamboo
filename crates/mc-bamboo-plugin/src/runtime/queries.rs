//! On-demand queries only. No ticking, chunk loading or cached world references.
use super::{Context, Handle, Status, abi, context, fill, text};
use mc_bamboo_data::{self as data, registries, world_registries};
use std::borrow::Cow;

const BIOMES: &str = "minecraft:worldgen/biome";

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
        abi::REGISTRY_DAMAGE_TYPE if data::world_data::bound() => {
            world_registries::id_of("minecraft:damage_type", key).map(|i| i as i32)
        }
        abi::REGISTRY_DAMAGE_TYPE => return Err(Status::UNAVAILABLE),
        abi::REGISTRY_BIOME if data::world_data::bound() => {
            world_registries::id_of(BIOMES, key).map(|i| i as i32)
        }
        abi::REGISTRY_BIOME => return Err(Status::UNAVAILABLE),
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
        abi::REGISTRY_DAMAGE_TYPE if data::world_data::bound() => {
            return world_registries::key("minecraft:damage_type", index).ok_or(Status::NOT_FOUND);
        }
        abi::REGISTRY_DAMAGE_TYPE => return Err(Status::UNAVAILABLE),
        abi::REGISTRY_BIOME if data::world_data::bound() => {
            return world_registries::key(BIOMES, index).ok_or(Status::NOT_FOUND);
        }
        abi::REGISTRY_BIOME => return Err(Status::UNAVAILABLE),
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
    if !data::world_data::bound() {
        return Err(Status::UNAVAILABLE);
    }
    key(kind, id)?;
    let tags = data::active_tags();
    if tags.group(registry).is_none() {
        return Err(Status::UNAVAILABLE);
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

pub(crate) unsafe extern "C" fn registry_id(kind: u8, name: abi::Str, out: *mut i32) -> Status {
    unsafe { fill(out, |_, _| input(name).and_then(|s| resolve(kind, s))) }
}
pub(crate) unsafe extern "C" fn registry_key(
    kind: u8,
    id: i32,
    out: *mut abi::TextBuffer,
) -> Status {
    context(|_, _| unsafe { text(out, key(kind, id).as_deref().map_err(|s| *s)) })
}
pub(crate) unsafe extern "C" fn in_tag(kind: u8, id: i32, tag: abi::Str, out: *mut u8) -> Status {
    unsafe {
        fill(out, |_, _| {
            input(tag).and_then(|s| tagged(kind, id, s)).map(u8::from)
        })
    }
}
pub(crate) unsafe extern "C" fn parse_state(value: abi::Str, out: *mut Handle) -> Status {
    unsafe { fill(out, |ctx, _| input(value).and_then(|s| ctx.parse_state(s))) }
}
pub(crate) unsafe extern "C" fn format_state(state: Handle, out: *mut abi::TextBuffer) -> Status {
    context(|ctx, _| unsafe { text(out, ctx.format_state(state).as_deref().map_err(|s| *s)) })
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

fn snapshot(ctx: &dyn Context, area: abi::Area) -> Result<Vec<Handle>, Status> {
    let n = volume(area)?;
    if n > 4096 {
        return Err(Status::REFUSED);
    }
    if !matches!(
        ctx.context_kind()?,
        abi::CONTEXT_ISLAND | abi::CONTEXT_WORLD
    ) {
        return Err(Status::UNAVAILABLE);
    }
    let mut states = Vec::with_capacity(n);
    for y in area.min.y..area.max.y {
        for z in area.min.z..area.max.z {
            for x in area.min.x..area.max.x {
                states.push(
                    match ctx.read_block(area.dimension, abi::BlockPos { x, y, z }) {
                        Ok(v) => v,
                        Err(Status::NOT_OWNED) => Handle::MAX,
                        Err(s) => return Err(s),
                    },
                );
            }
        }
    }
    Ok(states)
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
pub(crate) unsafe extern "C" fn snapshot_blocks(
    area: abi::Area,
    out: *mut Handle,
    capacity: u32,
    count: *mut u32,
) -> Status {
    context(|ctx, _| unsafe { copy_rows(out, capacity, count, snapshot(ctx, area)) })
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
    use super::*;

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
        let cells = snapshot(&Local, area).unwrap();
        assert_eq!(
            cells,
            [u64::MAX, 0, u64::MAX, 1, u64::MAX, 10, u64::MAX, 11]
        );
        let mut out = 123;
        let mut n = 0;
        assert_eq!(
            unsafe { copy_rows(&mut out, 1, &mut n, Ok(cells)) },
            Status::TOO_OLD
        );
        assert_eq!((out, n), (123, 8));
        area.max.x = i32::MAX;
        assert_eq!(volume(area), Err(Status::INVALID));
        area.max.x = 256;
        assert_eq!(volume(area), Err(Status::REFUSED));
        area.max.x = 16;
        area.max.y = 128;
        assert_eq!(snapshot(&Local, area), Err(Status::REFUSED));
        area.max.y = 0;
        assert_eq!(volume(area), Err(Status::INVALID));
    }
}
